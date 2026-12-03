"""The same pre- and post-processing in NumPy: what the native kernels are checked against."""
import numpy as np

MEAN = np.array([0.485, 0.456, 0.406], dtype=np.float32)
STD = np.array([0.229, 0.224, 0.225], dtype=np.float32)


def preprocess_numpy(img, oh, ow):
    h, w, _ = img.shape
    fy = np.clip((np.arange(oh, dtype=np.float32) + 0.5) * (h / oh) - 0.5, 0, h - 1)
    fx = np.clip((np.arange(ow, dtype=np.float32) + 0.5) * (w / ow) - 0.5, 0, w - 1)
    y0, x0 = fy.astype(int), fx.astype(int)
    y1, x1 = np.minimum(y0 + 1, h - 1), np.minimum(x0 + 1, w - 1)
    dy, dx = (fy - y0)[:, None, None], (fx - x0)[None, :, None]
    f = img.astype(np.float32)
    top = f[y0][:, x0] * (1 - dx) + f[y0][:, x1] * dx
    bottom = f[y1][:, x0] * (1 - dx) + f[y1][:, x1] * dx
    v = (top * (1 - dy) + bottom * dy) / 255
    return ((v - MEAN) / STD).transpose(2, 0, 1)


def nms_numpy(b, s, iou):
    order, keep = list(np.argsort(-s, kind="stable")), []
    area = (b[:, 2] - b[:, 0]) * (b[:, 3] - b[:, 1])
    while order:
        i = order.pop(0)
        keep.append(i)
        rest = np.array(order, dtype=int)
        if not len(rest):
            break
        w = np.clip(np.minimum(b[i, 2], b[rest, 2]) - np.maximum(b[i, 0], b[rest, 0]), 0, None)
        h = np.clip(np.minimum(b[i, 3], b[rest, 3]) - np.maximum(b[i, 1], b[rest, 1]), 0, None)
        inter = w * h
        order = [j for j, o in zip(rest, inter / (area[i] + area[rest] - inter)) if o <= iou]
    return keep
