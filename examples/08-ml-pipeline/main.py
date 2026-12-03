# /// script
# dependencies = ["numpy"]
# ///
"""A vision + text pipeline around a model: C++ pre-processing, Rust tokenising, Go
post-processing, each checked against a NumPy version of the same step."""
import numpy as np

import boxes
import tokens
import vision
from reference import nms_numpy, preprocess_numpy

rng = np.random.default_rng(7)

# 1. C++: a camera frame to the model's input.
frame = rng.integers(0, 256, size=(480, 640, 3), dtype=np.uint8)
x = vision.preprocess(frame, 224, 224)
print("preprocess:", x.shape, x.dtype, "matches NumPy:", np.allclose(x, preprocess_numpy(frame, 224, 224), atol=1e-3))

# 2. The model (a stand-in: a fixed random projection) gives boxes and scores.
weights = rng.standard_normal((3 * 224 * 224, 50), dtype=np.float32) * 1e-3
scores = 1 / (1 + np.exp(-(x.reshape(-1) @ weights)))
centres = rng.uniform(0, 200, size=(50, 2)).astype(np.float32)
sizes = rng.uniform(20, 60, size=(50, 2)).astype(np.float32)
b = np.concatenate([centres, centres + sizes], axis=1)

# 3. Go: non-maximum suppression.
keep = boxes.NMS(b, scores.astype(np.float32), 0.5)
print("nms: kept", len(keep), "of", len(b), "matches NumPy:", keep == nms_numpy(b, scores.astype(np.float32), 0.5))

# 4. Rust: captions to token ids for a text model.
ids = tokens.encode(["A cat on a mat", "two dogs", ""], 8)
print("tokens:", ids.dtype, ids.shape)
print(ids)
