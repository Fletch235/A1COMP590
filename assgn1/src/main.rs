use std::env;
use std::path::PathBuf;

use ffmpeg_sidecar::command::FfmpegCommand;
use workspace_root::get_workspace_root;

use std::fs::File;
use std::io::BufReader;
use std::io::{BufWriter, Write};

use bitbit::BitReader;
use bitbit::BitWriter;
use bitbit::MSB;

use toy_ac::decoder::Decoder;
use toy_ac::encoder::Encoder;
use toy_ac::symbol_model::VectorCountSymbolModel;

use ffmpeg_sidecar::event::StreamTypeSpecificData::Video;

mod predict;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Make sure ffmpeg is installed
    ffmpeg_sidecar::download::auto_download().unwrap();

    // Command line options
    // -verbose, -no_verbose                Default: -no_verbose
    // -report, -no_report                  Default: -report
    // -check_decode, -no_check_decode      Default: -no_check_decode
    // -skip_count n                        Default: -skip_count 0
    // -count n                             Default: -count 10
    // -in file_path                        Default: bourne.mp4 in data subdirectory of workplace
    // -out file_path                       Default: out.dat in data subdirectory of workplace
    // -log_stats, -no_log_stats            Default: -no_log_stats

    // Set up default values of options
    let mut verbose = false;
    let mut report = true;
    let mut check_decode = false;
    let mut log_stats = false;
    let mut skip_count = 0;
    let mut count = 10;

    let mut data_folder_path = get_workspace_root();
    data_folder_path.push("data");

    let mut input_file_path = data_folder_path.join("bourne.mp4");
    let mut output_file_path = data_folder_path.join("out.dat");

    parse_args(
        &mut verbose,
        &mut report,
        &mut check_decode,
        &mut log_stats,
        &mut skip_count,
        &mut count,
        &mut input_file_path,
        &mut output_file_path,
    );

    // Stats accumulators (populated during encoding when log_stats is true).
    let mut grad_hist    = vec![0u64; 256]; // histogram of raw gradient (clamped at 255)
    let mut ctx_hits     = vec![0u64; 256]; // how many pixels hit each context
    let mut ctx_res_sum  = vec![0u64; 256]; // sum of residual symbols per context

    // Run an FFmpeg command to decode video from inptu_file_path
    // Get output as grayscale (i.e., just the Y plane)

    let mut iter = FfmpegCommand::new() // <- Builder API like `std::process::Command`
        .input(input_file_path.to_str().unwrap())
        .format("rawvideo")
        .pix_fmt("gray8")
        .output("-")
        .spawn()? // <- Ordinary `std::process::Child`
        .iter()?; // <- Blocking iterator over logs and output

    // Figure out geometry of frame.
    let mut width = 0;
    let mut height = 0;

    let metadata = iter.collect_metadata()?;
    for i in 0..metadata.output_streams.len() {
        match &metadata.output_streams[i].type_specific_data {
            Video(vid_stream) => {
                width = vid_stream.width;
                height = vid_stream.height;

                if verbose {
                    println!(
                        "Found video stream at output stream index {} with dimensions {} x {}",
                        i, width, height
                    );
                }
                break;
            }
            _ => (),
        }
    }
    assert!(width != 0);
    assert!(height != 0);

    let output_file = match File::create(&output_file_path) {
        Err(_) => panic!("Error opening output file"),
        Ok(f) => f,
    };

    // Setup bit writer and arithmetic encoder.

    let mut buf_writer = BufWriter::new(output_file);
    let mut bw = BitWriter::new(&mut buf_writer);

    let mut enc = Encoder::new();

    // Set up 256 arithmetic coding contexts, one per possible predicted pixel value.
    let mut pdfs: Vec<VectorCountSymbolModel<u8>> = (0..256)
        .map(|_| VectorCountSymbolModel::new((0..=255u8).collect()))
        .collect();

    // Process frames
    for frame in iter.filter_frames() {
        if frame.frame_num < skip_count {
            if verbose {
                println!("Skipping frame {}", frame.frame_num);
            }
        } else if frame.frame_num < skip_count + count {
            let current_frame: Vec<u8> = frame.data; // <- raw pixel y values

            let bits_written_at_start = enc.bits_written();

            // Process pixels in row major order.
            for r in 0..height {
                for c in 0..width {
                    let pixel_index = (r * width + c) as usize;

                    // Predict from spatial neighbors in the current frame (JPEG-LS MED).
                    // Fold residual so small absolute differences get low symbol values.
                    let prediction = predict::med_predict(&current_frame, r, c, width);
                    let d_mod = ((current_frame[pixel_index] as i32)
                        - (prediction as i32)
                        + 256) % 256;
                    let pixel_difference = if d_mod == 0 {
                        0u8
                    } else if d_mod <= 128 {
                        (2 * d_mod - 1) as u8
                    } else {
                        (2 * (256 - d_mod)) as u8
                    };

                    let ctx = predict::grad_context(&current_frame, prediction, r, c, width);
                    enc.encode(&pixel_difference, &pdfs[ctx], &mut bw);
                    pdfs[ctx].incr_count(&pixel_difference);

                    if log_stats {
                        let g = predict::raw_gradient(&current_frame, r, c, width);
                        grad_hist[g.min(255) as usize] += 1;
                        ctx_hits[ctx] += 1;
                        ctx_res_sum[ctx] += pixel_difference as u64;
                    }
                }
            }

            let bits_written_at_end = enc.bits_written();

            if verbose {
                println!(
                    "frame: {}, compressed size (bits): {}",
                    frame.frame_num,
                    bits_written_at_end - bits_written_at_start
                );
            }
        } else {
            break;
        }
    }

    // Tie off arithmetic encoder and flush to file.
    enc.finish(&mut bw)?;
    bw.pad_to_byte()?;
    buf_writer.flush()?;

    // Decompress and check for correctness.
    if check_decode {
        let output_file = match File::open(&output_file_path) {
            Err(_) => panic!("Error opening output file"),
            Ok(f) => f,
        };
        let mut buf_reader = BufReader::new(output_file);
        let mut br: BitReader<_, MSB> = BitReader::new(&mut buf_reader);

        let iter = FfmpegCommand::new() // <- Builder API like `std::process::Command`
            .input(input_file_path.to_str().unwrap())
            .format("rawvideo")
            .pix_fmt("gray8")
            .output("-")
            .spawn()? // <- Ordinary `std::process::Child`
            .iter()?; // <- Blocking iterator over logs and output

        let mut dec = Decoder::new();

        let mut pdfs: Vec<VectorCountSymbolModel<u8>> = (0..256)
            .map(|_| VectorCountSymbolModel::new((0..=255u8).collect()))
            .collect();

        'outer_loop:
        for frame in iter.filter_frames() {
            if frame.frame_num < skip_count + count {
                if verbose {
                    print!("Checking frame: {} ... ", frame.frame_num);
                }

                let current_frame: Vec<u8> = frame.data; // <- raw pixel y values

                // Decoder reconstructs pixels spatially, so it needs its own buffer
                // that it fills in row-major order as it goes.
                let mut decoded_frame = vec![0u8; (width * height) as usize];

                // Process pixels in row major order.
                for r in 0..height {
                    for c in 0..width {
                        let pixel_index = (r * width + c) as usize;
                        let prediction = predict::med_predict(&decoded_frame, r, c, width);
                        let ctx = predict::grad_context(&decoded_frame, prediction, r, c, width);
                        let decoded_pixel_difference = dec.decode(&pdfs[ctx], &mut br).to_owned();
                        pdfs[ctx].incr_count(&decoded_pixel_difference);

                        // Invert the folded mapping back to a modular difference,
                        // then recover the pixel value.
                        let d_mod = if decoded_pixel_difference == 0 {
                            0u32
                        } else if decoded_pixel_difference % 2 == 1 {
                            (decoded_pixel_difference as u32 + 1) / 2
                        } else {
                            256 - decoded_pixel_difference as u32 / 2
                        };
                        let pixel_value = ((prediction as u32 + d_mod) % 256) as u8;
                        decoded_frame[pixel_index] = pixel_value;

                        if pixel_value != current_frame[pixel_index] {
                            println!(
                                " error at ({}, {}), should decode {}, got {}",
                                c, r, current_frame[pixel_index], pixel_value
                            );
                            println!("Abandoning check of remaining frames");
                            break 'outer_loop;
                        }
                    }
                }
                println!("correct.");
            } else {
                break 'outer_loop;
            }
        }
    }

    // Emit gradient stats report
    if log_stats {
        let total: u64 = grad_hist.iter().sum();
        let t = [6u32, 20, 60]; // current thresholds
        let b0: u64 = grad_hist[0..=(t[0] as usize)].iter().sum();
        let b1: u64 = grad_hist[(t[0] as usize + 1)..=(t[1] as usize)].iter().sum();
        let b2: u64 = grad_hist[(t[1] as usize + 1)..=(t[2] as usize)].iter().sum();
        let b3: u64 = grad_hist[(t[2] as usize + 1)..].iter().sum();

        println!("\n=== Gradient Stats ({} frames, {} pixels) ===", count, total);
        println!("Current bucket occupancy (thresholds {}/{}/{}):", t[0], t[1], t[2]);
        println!("  level 0 (0-{:>3}):   {:5.1}%", t[0], 100.0 * b0 as f64 / total as f64);
        println!("  level 1 ({:>3}-{:>3}): {:5.1}%", t[0]+1, t[1], 100.0 * b1 as f64 / total as f64);
        println!("  level 2 ({:>3}-{:>3}): {:5.1}%", t[1]+1, t[2], 100.0 * b2 as f64 / total as f64);
        println!("  level 3 ({:>3}+):   {:5.1}%", t[2]+1, 100.0 * b3 as f64 / total as f64);

        // Find percentile thresholds for an equal-frequency 4-way split
        let targets = [total / 4, total / 2, 3 * total / 4];
        let mut pcts = [0u32; 3];
        let mut cum = 0u64;
        let mut pi = 0;
        for (i, &h) in grad_hist.iter().enumerate() {
            cum += h;
            while pi < 3 && cum >= targets[pi] {
                pcts[pi] = i as u32;
                pi += 1;
            }
        }
        println!("Suggested equal-frequency thresholds: {}/{}/{}", pcts[0], pcts[1], pcts[2]);

        // Average residual per gradient level (32 × 8 = 256 contexts; 24 levels active)
        let level_range = [(0,8),(8,16),(16,24),(24,32),(32,40),(40,48),(48,56),(56,64),
                           (64,72),(72,80),(80,88),(88,96),(96,104),(104,112),(112,120),(120,128),
                           (128,136),(136,144),(144,152),(152,160),(160,168),(168,176),(176,184),(184,192)];
        println!("Average residual symbol per gradient level:");
        for (lvl, (lo, hi)) in level_range.iter().enumerate() {
            let hits: u64 = ctx_hits[*lo..*hi].iter().sum();
            let rsum: u64 = ctx_res_sum[*lo..*hi].iter().sum();
            if hits > 0 {
                println!("  level {}: {:6.3}  ({} pixels)", lvl, rsum as f64 / hits as f64, hits);
            }
        }
    }

    // Emit report
    if report {
        println!(
            "{} frames encoded, average size (bits): {}, compression ratio: {:.2}",
            count,
            enc.bits_written() / count as u64,
            (width as u64 * height as u64 * 8 * count as u64) as f64 / enc.bits_written() as f64
        )
    }

    Ok(())
}

fn parse_args(
    verbose: &mut bool,
    report: &mut bool,
    check_decode: &mut bool,
    log_stats: &mut bool,
    skip_count: &mut u32,
    count: &mut u32,
    input_file_path: &mut PathBuf,
    output_file_path: &mut PathBuf,
) -> () {
    let mut args = env::args().skip(1);

    while let Some(arg) = args.next() {
        if arg == "-verbose" {
            *verbose = true;
        } else if arg == "-no_verbose" {
            *verbose = false;
        } else if arg == "-report" {
            *report = true;
        } else if arg == "-no_report" {
            *report = false;
        } else if arg == "-check_decode" {
            *check_decode = true;
        } else if arg == "-no_check_decode" {
            *check_decode = false;
        } else if arg == "-log_stats" {
            *log_stats = true;
        } else if arg == "-no_log_stats" {
            *log_stats = false;
        } else if arg == "-skip_count" {
            match args.next() {
                Some(skip_count_string) => {
                    *skip_count = skip_count_string.parse::<u32>().unwrap();
                }
                None => {
                    panic!("Expected count after -skip_count option");
                }
            }
        } else if arg == "-count" {
            match args.next() {
                Some(count_string) => {
                    *count = count_string.parse::<u32>().unwrap();
                }
                None => {
                    panic!("Expected count after -count option");
                }
            }
        } else if arg == "-in" {
            match args.next() {
                Some(input_file_path_string) => {
                    *input_file_path = PathBuf::from(input_file_path_string);
                }
                None => {
                    panic!("Expected input file name after -in option");
                }
            }
        } else if arg == "-out" {
            match args.next() {
                Some(output_file_path_string) => {
                    *output_file_path = PathBuf::from(output_file_path_string);
                }
                None => {
                    panic!("Expected output file name after -out option");
                }
            }
        }
    }
}
