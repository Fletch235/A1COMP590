# Assignment 1
## Rules
- Compress each pixel one at a time.
- The compression must be lossless (you get back exactly what went in).
- Limited to 256 arithmetic coding contexts.

## Approach

### 1. Set baseline
- Decoded `bourne.mp4` to set baseline for compression ratio
- Current Ratio: **2.36×**

### 2. Folded residual encoding + 256 contexts
- Replaced raw residual with a folded modular mapping so small absolute errors map to small symbols: `0→0`, `d≤128→2d-1`, `d>128→2*(256-d)`
- Split into multiple arithmetic coding contexts
- Current Ratio: **2.76×** 

### 3. JPEG-LS MED spatial predictor
- Switched from temporal to spatial prediction within each frame
- Predictor uses the JPEG-LS Median Edge Detector (MED) with left, above, and diagonal neighbors
- Current Ratio: **10.11×** 

### 4. Gradient-based contexts (4 levels × 64 bins)
- Added context selection based on local gradient magnitude to adapt the model to edge vs. flat regions
- Gradient: `|above_right−above| + |above−diag| + |diag−left|` (JPEG-LS g1+g2+g3)
- Current Ratio: **11.20×** 

### 5. Gradient contexts - 8 levels × 32 brightness bins
- Increased gradient quantization levels and added brightness bins derived from the prediction value (`bright = prediction >> 5`, 8 bins)
- Context: `level * 8 + bright` (256 contexts)
- Current Ratio: **12.50×** 

### 6. Gradient contexts - 16 levels × 16 bins
- Re-balanced the level/brightness split
- Current Ratio: **12.57×**

### 7. Gradient contexts - 32 levels × 8 bins (final)
- Tuned thresholds to 24 active gradient levels with equal-frequency spacing
- `bright = prediction >> 5` (8 bins)
- Current Ratio: **12.61×**

---

## Final Result

| Compression Ratio |
|-------------------|
| **12.61×** |
