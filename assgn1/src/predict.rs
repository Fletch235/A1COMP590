// Raw gradient magnitude |g1|+|g2|+|g3| at pixel (r,c), used for stats logging.
// Returns 0 for edge pixels where the full neighborhood isn't available.
pub fn raw_gradient(frame: &[u8], r: u32, c: u32, width: u32) -> u32 {
    if r == 0 || c == 0 {
        return 0;
    }
    let left  = frame[(r * width + c - 1) as usize] as i32;
    let above = frame[((r - 1) * width + c) as usize] as i32;
    let diag  = frame[((r - 1) * width + c - 1) as usize] as i32;
    let above_right = if c + 1 < width {
        frame[((r - 1) * width + c + 1) as usize] as i32
    } else {
        above
    };
    ((above_right - above).abs()
        + (above - diag).abs()
        + (diag - left).abs()) as u32
}

// JPEG-LS MED spatial predictor.
// Uses left, above, and diagonal neighbors already present in `frame`.
// Edge handling: first pixel predicts 128; first row predicts left; first col predicts above.
pub fn med_predict(frame: &[u8], r: u32, c: u32, width: u32) -> u8 {
    if r == 0 && c == 0 {
        return 128;
    }
    if r == 0 {
        return frame[(r * width + c - 1) as usize];
    }
    if c == 0 {
        return frame[((r - 1) * width + c) as usize];
    }
    let left  = frame[(r * width + c - 1) as usize] as i32;
    let above = frame[((r - 1) * width + c) as usize] as i32;
    let diag  = frame[((r - 1) * width + c - 1) as usize] as i32;
    if diag >= left.max(above) {
        left.min(above) as u8
    } else if diag <= left.min(above) {
        left.max(above) as u8
    } else {
        (left + above - diag).clamp(0, 255) as u8
    }
}

// Context index combining gradient magnitude (32 levels) and coarse predicted value (8 levels).
// 32 * 8 = 256 contexts total; 24 gradient levels are active (grad can reach 3*255=765 max,
// but high values are extremely rare so levels 24-31 are left as dead context slots).
// Gradient = |above_right - above| + |above - diag| + |diag - left| (JPEG-LS g1+g2+g3).
// Edge pixels (r==0 or c==0) fall into the flat gradient bucket (level 0).
pub fn grad_context(frame: &[u8], prediction: u8, r: u32, c: u32, width: u32) -> usize {
    let bright = (prediction >> 5) as usize; // 0..7

    if r == 0 || c == 0 {
        return bright;
    }

    let left  = frame[(r * width + c - 1) as usize] as i32;
    let above = frame[((r - 1) * width + c) as usize] as i32;
    let diag  = frame[((r - 1) * width + c - 1) as usize] as i32;
    let above_right = if c + 1 < width {
        frame[((r - 1) * width + c + 1) as usize] as i32
    } else {
        above
    };

    let grad = (above_right - above).abs()
             + (above - diag).abs()
             + (diag - left).abs();

    // 24 active gradient levels with fine-grained thresholds tuned to observed distribution.
    let level = if grad == 0        { 0usize }
                else if grad == 1   { 1 }
                else if grad == 2   { 2 }
                else if grad == 3   { 3 }
                else if grad == 4   { 4 }
                else if grad == 5   { 5 }
                else if grad == 6   { 6 }
                else if grad <= 8   { 7 }
                else if grad <= 10  { 8 }
                else if grad <= 13  { 9 }
                else if grad <= 16  { 10 }
                else if grad <= 20  { 11 }
                else if grad <= 25  { 12 }
                else if grad <= 31  { 13 }
                else if grad <= 39  { 14 }
                else if grad <= 49  { 15 }
                else if grad <= 61  { 16 }
                else if grad <= 76  { 17 }
                else if grad <= 95  { 18 }
                else if grad <= 118 { 19 }
                else if grad <= 147 { 20 }
                else if grad <= 183 { 21 }
                else if grad <= 228 { 22 }
                else                { 23 };

    level * 8 + bright
}
