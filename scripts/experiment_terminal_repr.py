#!/usr/bin/env python3
"""Compare raw-terminal, measured-feature, hybrid and self-supervised representations.

The pretraining objectives are lightweight NumPy approximations inspired by
TS2Vec temporal contrastive learning and V-JEPA latent prediction. They are
not reference implementations of either paper.
"""
import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import time

import numpy as np

LABELS = {"idle": 0, "working": 1, "approval": 2}
NAMES = ["Quiet", "Running", "Waiting"]
RAW_BUCKETS = 512
RAW_DIM = RAW_BUCKETS * 2
MANUAL_START = 6


def read_jsonl(path):
    rows = []
    for line in Path(path).read_text(errors="replace").splitlines():
        try:
            row = json.loads(line)
        except Exception:
            continue
        if isinstance(row, dict) and row.get("screen") and row.get("features"):
            if row.get("label") in LABELS:
                rows.append(row)
    return rows


def raw_encode(lines):
    """Position-aware UTF-8 byte-trigram bag from the meaningful visible screen."""
    x = np.zeros(RAW_DIM, dtype=np.float32)
    end_row = max((i + 1 for i, line in enumerate(lines)
                   if line.encode("utf-8", errors="replace").strip(b" \t\n\r\v\f")), default=0)
    window = lines[max(0, end_row - 48):end_row]
    for row, line in enumerate(reversed(window)):
        data = line.encode("utf-8", errors="replace")[:384]
        start = next((i for i, b in enumerate(data) if b not in (9, 10, 13, 32)), None)
        if start is None:
            continue
        end = max(i for i, b in enumerate(data) if b not in (9, 10, 13, 32))
        seq = [2] + [b + 1 if b < 255 else 256 for b in data[start:end + 1]] + [3]
        pos = ((row // 4 + 1) * 2246822519) & 0xFFFFFFFF
        for i in range(len(seq) - 2):
            a, b, c = seq[i:i + 3]
            h = ((((a * 257 + b) * 257 + c) * 2654435761) & 0xFFFFFFFF)
            x[(h >> 20) & (RAW_BUCKETS - 1)] += 1.0
            x[RAW_BUCKETS + (((h ^ pos) >> 20) & (RAW_BUCKETS - 1))] += 1.0
    x = np.sqrt(x)
    norm = float(np.linalg.norm(x))
    if norm:
        x /= norm
    return x


def prepare(rows):
    raw = np.stack([raw_encode(r["screen"]) for r in rows]).astype(np.float32)
    features = np.asarray([r["features"][MANUAL_START:] for r in rows], dtype=np.float32)
    if features.shape[1] != 80:
        raise ValueError(f"expected 80 measured features, got {features.shape}")
    y = np.asarray([LABELS[r["label"]] for r in rows], dtype=np.int64)
    return raw, features, y

def screen_mlp_encode(lines):
    """Exact 8192-bin character-trigram encoder used by the bundled Screen MLP."""
    x = np.zeros(8192, dtype=np.bool_)
    end_row = max((i + 1 for i, line in enumerate(lines)
                   if line.encode("utf-8", errors="replace").strip(b" \t\n\r\v\f")), default=0)
    window = lines[max(0, end_row - 16):end_row]
    for row, line in enumerate(reversed(window)):
        data = line.encode("utf-8", errors="replace")[:512]
        whitespace = (9, 10, 11, 12, 13, 32)
        start = next((i for i, b in enumerate(data) if b not in whitespace), None)
        if start is None:
            continue
        end = max(i for i, b in enumerate(data) if b not in whitespace)
        lower = lambda value: value + 32 if 65 <= value <= 90 else value
        a = 2
        b = lower(data[start])
        position = ((row // 4 + 1) * 2246822519) & 0xFFFFFFFF
        for c0 in data[start + 1:end + 1]:
            c = lower(c0)
            h = ((((a * 257 + b) * 257 + c) * 2654435761) & 0xFFFFFFFF)
            x[(h >> 20) & 4095] = True
            x[4096 + (((h ^ position) >> 20) & 4095)] = True
            a, b = b, c
        c = 3
        h = ((((a * 257 + b) * 257 + c) * 2654435761) & 0xFFFFFFFF)
        x[(h >> 20) & 4095] = True
        x[4096 + (((h ^ position) >> 20) & 4095)] = True
    return x


def bundled_screen_mlp_features(rows, return_probs=False):
    root = Path(__file__).resolve().parents[1]
    model = json.loads((root / "crates/forge-app/src/agent_shadow/screen_mlp.json").read_text())
    first = np.asarray(model["first"], dtype=np.int32)
    second = np.asarray(model["second"], dtype=np.float32)
    outputs, predictions = [], []
    for row in rows:
        encoded = screen_mlp_encode(row["screen"])
        count = int(encoded.sum())
        hidden = np.maximum(encoded.astype(np.int32) @ first, 0).astype(np.float32)
        if count:
            hidden /= np.sqrt(count)
        logits = (hidden @ second) * float(model["scale"])
        outputs.append(hidden)
        predictions.append(softmax(logits[None, :])[0])
    features = np.stack(outputs).astype(np.float32)
    return (features, np.stack(predictions)) if return_probs else features


def masked_pretrain(raw, latent=32, epochs=24, seed=7, lr=0.002):
    """Masked denoising pretraining inspired by UI-BERT/VideoMAE objectives."""
    rng = np.random.default_rng(seed)
    n, dim = raw.shape
    params = {
        "w1": rng.normal(0, np.sqrt(1.0 / dim), (dim, latent)).astype(np.float32),
        "b1": np.zeros(latent, np.float32),
        "w2": rng.normal(0, np.sqrt(1.0 / latent), (latent, dim)).astype(np.float32),
        "b2": np.zeros(dim, np.float32),
    }
    opt = adam_init(params)
    step = 0
    batch = 128
    positive_weight = 5.0
    for _ in range(epochs):
        order = rng.permutation(n)
        for start in range(0, n, batch):
            ids = order[start:start + batch]
            target = (raw[ids] > 0).astype(np.float32)
            keep = (rng.random(target.shape) >= 0.25).astype(np.float32)
            masked = raw[ids] * keep
            pre = masked @ params["w1"] + params["b1"]
            z = np.tanh(pre)
            logits = z @ params["w2"] + params["b2"]
            pred = 1.0 / (1.0 + np.exp(-np.clip(logits, -20, 20)))
            weight = np.where(target > 0, positive_weight, 1.0)
            grad_logits = (pred - target) * weight / (len(ids) * dim)
            grads = {
                "w2": z.T @ grad_logits,
                "b2": grad_logits.sum(axis=0),
            }
            dz = (grad_logits @ params["w2"].T) * (1.0 - z * z)
            grads["w1"] = masked.T @ dz + 1e-5 * params["w1"]
            grads["b1"] = dz.sum(axis=0)
            step += 1
            adam_step(params, grads, opt, step, lr)
    return {"w": params["w1"], "b": params["b1"],
            "decoder_w": params["w2"], "decoder_b": params["b2"]}


def masked_encoder_output(encoder, raw):
    return np.tanh(raw @ encoder["w"] + encoder["b"]).astype(np.float32)


def session_key(row):
    # Synthetic replay fixtures intentionally reuse agent labels across sessions.
    return (Path(row["file"]).name, row.get("session_index", row["agent"]))


def source_key(row):
    name = Path(row["file"]).name
    return "synthetic" if name == "sequence-synthetic.json" else "real"


def source_balanced_weights(rows, y):
    groups = defaultdict(list)
    for i, row in enumerate(rows):
        groups[(source_key(row), int(y[i]), session_key(row))].append(i)
    sources = sorted({key[0] for key in groups})
    class_counts = {
        source: len({key[1] for key in groups if key[0] == source})
        for source in sources
    }
    session_counts = {
        (source, cls): len({key[2] for key in groups if key[0] == source and key[1] == cls})
        for source in sources for cls in range(3)
    }
    weights = np.zeros(len(rows), dtype=np.float32)
    for (source, cls, _), indices in groups.items():
        w = 1.0 / (len(sources) * class_counts[source] *
                   session_counts[(source, cls)] * len(indices))
        weights[indices] = w
    weights *= len(weights) / max(float(weights.sum()), 1e-12)
    return weights


def standardize_train(train, *others):
    mean = train.mean(axis=0, keepdims=True)
    scale = train.std(axis=0, keepdims=True)
    scale[scale < 1e-5] = 1.0
    return [(x - mean) / scale for x in (train, *others)], (mean, scale)


def softmax(x):
    x = x - x.max(axis=1, keepdims=True)
    e = np.exp(x)
    return e / np.maximum(e.sum(axis=1, keepdims=True), 1e-12)


def adam_init(params):
    return ({k: np.zeros_like(v) for k, v in params.items()},
            {k: np.zeros_like(v) for k, v in params.items()})


def adam_step(params, grads, state, step, lr):
    m, v = state
    for key in params:
        g = grads[key]
        m[key] = 0.9 * m[key] + 0.1 * g
        v[key] = 0.999 * v[key] + 0.001 * g * g
        mh = m[key] / (1.0 - 0.9 ** step)
        vh = v[key] / (1.0 - 0.999 ** step)
        params[key] -= lr * mh / (np.sqrt(vh) + 1e-8)


def fit_classifier(x, y, weights, hidden=32, epochs=60, seed=7, lr=0.004):
    rng = np.random.default_rng(seed)
    n, dim = x.shape
    params = {
        "w1": rng.normal(0, np.sqrt(2.0 / dim), (dim, hidden)).astype(np.float32),
        "b1": np.zeros(hidden, np.float32),
        "w2": rng.normal(0, np.sqrt(2.0 / hidden), (hidden, 3)).astype(np.float32),
        "b2": np.zeros(3, np.float32),
    }
    opt = adam_init(params)
    step = 0
    batch = min(128, n)
    eye = np.eye(3, dtype=np.float32)
    for _ in range(epochs):
        order = rng.permutation(n)
        for start in range(0, n, batch):
            ids = order[start:start + batch]
            xb, yb, wb = x[ids], y[ids], weights[ids]
            pre = xb @ params["w1"] + params["b1"]
            h = np.maximum(pre, 0.0)
            p = softmax(h @ params["w2"] + params["b2"])
            dz = (p - eye[yb]) * (wb / max(float(wb.sum()), 1e-8))[:, None]
            grads = {
                "w2": h.T @ dz,
                "b2": dz.sum(axis=0),
            }
            dh = (dz @ params["w2"].T) * (pre > 0)
            grads["w1"] = xb.T @ dh + 1e-5 * params["w1"]
            grads["b1"] = dh.sum(axis=0)
            step += 1
            adam_step(params, grads, opt, step, lr)
    return params


def classifier_probs(model, x):
    h = np.maximum(x @ model["w1"] + model["b1"], 0.0)
    return softmax(h @ model["w2"] + model["b2"])


def make_temporal_pairs(raw, rows, min_similarity=0.20):
    sessions = defaultdict(list)
    for i, row in enumerate(rows):
        sessions[session_key(row)].append(i)
    pairs = [(i, i) for i in range(len(rows))]
    for indices in sessions.values():
        for i, j in zip(indices, indices[1:]):
            denom = np.linalg.norm(raw[i]) * np.linalg.norm(raw[j]) + 1e-8
            similarity = float(raw[i] @ raw[j] / denom)
            if similarity >= min_similarity:
                pairs.append((i, j))
    return np.asarray(pairs, dtype=np.int64)


def make_adjacent_pairs(rows, max_gap_ms=5000):
    sessions = defaultdict(list)
    for i, row in enumerate(rows):
        sessions[session_key(row)].append(i)
    pairs = []
    for indices in sessions.values():
        indices.sort(key=lambda i: rows[i].get("ms", i))
        for i, j in zip(indices, indices[1:]):
            gap = rows[j].get("ms", j) - rows[i].get("ms", i)
            if 0 < gap <= max_gap_ms:
                pairs.append((i, j))
    if not pairs:
        raise ValueError("no adjacent temporal pairs for future-latent pretraining")
    return np.asarray(pairs, dtype=np.int64)


def augment(x, rng, drop=0.16):
    mask = (rng.random(x.shape) >= drop).astype(np.float32)
    return x * mask


def contrastive_pretrain(raw, pairs, latent=32, epochs=24, seed=7, lr=0.002):
    """TS2Vec-inspired temporal/instance contrastive encoder."""
    rng = np.random.default_rng(seed)
    dim = raw.shape[1]
    params = {
        "w": rng.normal(0, np.sqrt(1.0 / dim), (dim, latent)).astype(np.float32),
        "b": np.zeros(latent, np.float32),
    }
    opt = adam_init(params)
    batch = 96
    temperature = 0.18
    eye_cache = {}
    step = 0
    for _ in range(epochs):
        order = rng.permutation(len(pairs))
        for start in range(0, len(order), batch):
            selected = pairs[order[start:start + batch]]
            if len(selected) < 4:
                continue
            ia, ib = selected[:, 0], selected[:, 1]
            xa = augment(raw[ia], rng)
            xb = augment(raw[ib], rng)
            za = np.tanh(xa @ params["w"] + params["b"])
            zb = np.tanh(xb @ params["w"] + params["b"])
            na = np.linalg.norm(za, axis=1, keepdims=True).clip(1e-6)
            nb = np.linalg.norm(zb, axis=1, keepdims=True).clip(1e-6)
            a, b = za / na, zb / nb
            logits = (a @ b.T) / temperature
            p_ab = softmax(logits)
            p_ba = softmax(logits.T)
            n = len(selected)
            eye = eye_cache.setdefault(n, np.eye(n, dtype=np.float32))
            grad_logits = (p_ab - eye + (p_ba.T - eye)) / (2.0 * n * temperature)
            ga = (grad_logits @ b)
            gb = (grad_logits.T @ a)
            ga = (ga - a * np.sum(ga * a, axis=1, keepdims=True)) / na
            gb = (gb - b * np.sum(gb * b, axis=1, keepdims=True)) / nb
            pa = ga * (1.0 - za * za)
            pb = gb * (1.0 - zb * zb)
            grads = {
                "w": xa.T @ pa + xb.T @ pb + 1e-5 * params["w"],
                "b": pa.sum(axis=0) + pb.sum(axis=0),
            }
            step += 1
            adam_step(params, grads, opt, step, lr)
    return params


def encoder_output(encoder, raw):
    return np.tanh(raw @ encoder["w"] + encoder["b"]).astype(np.float32)



def future_latent_pretrain(raw, rows, latent=32, epochs=60, seed=7, lr=0.0015, ema=0.995):
    """JEPA-inspired predictor: context encoder predicts an EMA target's next latent."""
    pairs = make_adjacent_pairs(rows)
    ia, ib = pairs[:, 0], pairs[:, 1]
    rng = np.random.default_rng(seed)
    dim = raw.shape[1]
    params = {
        "enc_w": rng.normal(0, np.sqrt(1.0 / dim), (dim, latent)).astype(np.float32),
        "enc_b": np.zeros(latent, np.float32),
        "pred_w1": rng.normal(0, np.sqrt(1.0 / latent), (latent, latent)).astype(np.float32),
        "pred_b1": np.zeros(latent, np.float32),
        "pred_w2": rng.normal(0, np.sqrt(1.0 / latent), (latent, latent)).astype(np.float32),
        "pred_b2": np.zeros(latent, np.float32),
    }
    target_w = params["enc_w"].copy()
    target_b = params["enc_b"].copy()
    opt = adam_init(params)
    batch = min(96, len(ia))
    step = 0
    for _ in range(epochs):
        order = rng.permutation(len(ia))
        for start in range(0, len(order), batch):
            ids = order[start:start + batch]
            xa = augment(raw[ia[ids]], rng, drop=0.10)
            xb = augment(raw[ib[ids]], rng, drop=0.10)
            target = np.tanh(xb @ target_w + target_b)
            mean = target.mean(axis=0, keepdims=True)
            scale = target.std(axis=0, keepdims=True)
            scale[scale < 0.05] = 1.0
            target = np.clip((target - mean) / scale, -4.0, 4.0)

            enc_pre = xa @ params["enc_w"] + params["enc_b"]
            z = np.tanh(enc_pre)
            pred_pre = z @ params["pred_w1"] + params["pred_b1"]
            h = np.tanh(pred_pre)
            pred = h @ params["pred_w2"] + params["pred_b2"]
            err = (pred - target) * (2.0 / (len(ids) * latent))
            grads = {
                "pred_w2": h.T @ err,
                "pred_b2": err.sum(axis=0),
            }
            dh = (err @ params["pred_w2"].T) * (1.0 - h * h)
            grads["pred_w1"] = z.T @ dh + 1e-5 * params["pred_w1"]
            grads["pred_b1"] = dh.sum(axis=0)
            dz = (dh @ params["pred_w1"].T) * (1.0 - z * z)
            grads["enc_w"] = xa.T @ dz + 1e-5 * params["enc_w"]
            grads["enc_b"] = dz.sum(axis=0)
            step += 1
            adam_step(params, grads, opt, step, lr)

            target_w = ema * target_w + (1.0 - ema) * params["enc_w"]
            target_b = ema * target_b + (1.0 - ema) * params["enc_b"]

    encoder = {"w": params["enc_w"], "b": params["enc_b"]}
    predictor = {
        "w1": params["pred_w1"], "b1": params["pred_b1"],
        "w2": params["pred_w2"], "b2": params["pred_b2"],
    }
    return encoder, predictor

def predict_future(predictor, z):
    h = np.tanh(z @ predictor["w1"] + predictor["b1"])
    return h @ predictor["w2"] + predictor["b2"]


def temporal_features(z, manual, rows, predictor):
    sessions = defaultdict(list)
    for i, row in enumerate(rows):
        sessions[session_key(row)].append(i)
    previous = np.zeros_like(z)
    predicted = np.zeros_like(z)
    residual = np.zeros_like(z)
    for indices in sessions.values():
        for pos, idx in enumerate(indices):
            if pos:
                prev = z[indices[pos - 1]]
                previous[idx] = prev
                predicted[idx] = predict_future(predictor, prev[None, :])[0]
                residual[idx] = z[idx] - predicted[idx]
    return np.concatenate([z, previous, predicted, residual, manual], axis=1)


def transition_stats(rows, pred):
    groups = defaultdict(list)
    for i, row in enumerate(rows):
        groups[session_key(row)].append(i)
    latencies, waiting_latencies = [], []
    missed, waiting_missed = 0, 0
    transition_count, waiting_count = 0, 0
    for indices in groups.values():
        indices.sort(key=lambda i: rows[i].get("ms", i))
        truth = [LABELS[rows[i]["label"]] for i in indices]
        for pos in range(1, len(indices)):
            if truth[pos] == truth[pos - 1]:
                continue
            transition_count += 1
            target = truth[pos]
            end = pos + 1
            while end < len(indices) and truth[end] == target:
                end += 1
            hit = next((j for j in range(pos, end) if pred[indices[j]] == target), None)
            if hit is None:
                missed += 1
                if target == 2:
                    waiting_missed += 1
            else:
                first = rows[indices[pos]].get("ms", pos)
                detected = rows[indices[hit]].get("ms", hit)
                latency = max(0, float(detected - first))
                latencies.append(latency)
                if target == 2:
                    waiting_latencies.append(latency)
            if target == 2:
                waiting_count += 1
    def summary(values):
        if not values:
            return {"p50_ms": None, "p90_ms": None, "p95_ms": None, "mean_ms": None}
        a = np.asarray(values, dtype=np.float64)
        return {"p50_ms": float(np.percentile(a, 50)), "p90_ms": float(np.percentile(a, 90)),
                "p95_ms": float(np.percentile(a, 95)), "mean_ms": float(a.mean())}
    return {
        "count": transition_count,
        "detected": transition_count - missed,
        "missed": missed,
        "detection_rate": (transition_count - missed) / max(transition_count, 1),
        "latency": summary(latencies),
        "waiting_onsets": waiting_count,
        "waiting_missed": waiting_missed,
        "waiting_detection_rate": (waiting_count - waiting_missed) / max(waiting_count, 1),
        "waiting_latency": summary(waiting_latencies),
    }


def summarize_predictions(rows, pred, argmax_pred=None, confidence=None):
    y = np.asarray([LABELS[r["label"]] for r in rows], dtype=np.int64)
    confusion = np.zeros((3, 3), dtype=int)
    unknown_by_true = np.zeros(3, dtype=int)
    for truth, guess in zip(y, pred):
        if guess < 0:
            unknown_by_true[truth] += 1
        else:
            confusion[truth, guess] += 1
    per_class = []
    f1s = []
    for cls in range(3):
        tp = confusion[cls, cls]
        precision = tp / max(int(confusion[:, cls].sum()), 1)
        recall = tp / max(int(confusion[cls, :].sum() + unknown_by_true[cls]), 1)
        f1 = 2 * precision * recall / max(precision + recall, 1e-12)
        f1s.append(f1)
        per_class.append({"class": NAMES[cls], "precision": precision, "recall": recall,
                          "f1": f1, "support": int(np.sum(y == cls)),
                          "unknown": int(unknown_by_true[cls])})
    groups = defaultdict(list)
    for i, row in enumerate(rows):
        groups[(session_key(row), row.get("phase", row["label"]))].append(i)
    first_ok = 0
    stable_ok = 0
    for indices in groups.values():
        indices.sort(key=lambda i: rows[i].get("ms", i))
        first_ok += int(pred[indices[0]] == y[indices[0]])
        stable_ok += int(all(pred[i] == y[i] for i in indices))
    waiting_tp = int(confusion[2, 2])
    waiting_fp = int(confusion[0, 2] + confusion[1, 2])
    waiting_fn = int(unknown_by_true[2] + confusion[2, 0] + confusion[2, 1])
    per_agent = {}
    for agent in sorted({r["agent"] for r in rows}):
        ids = [i for i, r in enumerate(rows) if r["agent"] == agent]
        per_agent[agent] = {
            "n": len(ids),
            "accuracy": float(np.mean(pred[ids] == y[ids])),
            "waiting_support": int(np.sum(y[ids] == 2)),
            "waiting_recall": (int(np.sum((y[ids] == 2) & (pred[ids] == 2))) /
                               max(int(np.sum(y[ids] == 2)), 1)),
        }
    by_size = defaultdict(list)
    for i, row in enumerate(rows):
        size = row.get("size")
        if isinstance(size, list) and len(size) == 2:
            by_size[f"{size[0]}x{size[1]}"].append(i)
    size_stats = {
        size: {"frames": len(ids), "accuracy": float(np.mean(pred[ids] == y[ids]))}
        for size, ids in sorted(by_size.items()) if len(ids) >= 20
    }
    transitions = transition_stats(rows, pred)
    result = {
        "frames": len(rows),
        "sessions": len({session_key(r) for r in rows}),
        "phases": len(groups),
        "accuracy": float(np.mean(pred == y)),
        "macro_f1": float(np.mean(f1s)),
        "phase_first_accuracy": first_ok / max(len(groups), 1),
        "phase_stable_accuracy": stable_ok / max(len(groups), 1),
        "coverage_at_065": float(np.mean(pred >= 0)),
        "unknown_count_at_065": int(np.sum(pred < 0)),
        "unknown_by_true_class": unknown_by_true.tolist(),
        "confusion": confusion.tolist(),
        "per_class": per_class,
        "waiting_precision": waiting_tp / max(waiting_tp + waiting_fp, 1),
        "waiting_recall": waiting_tp / max(waiting_tp + waiting_fn, 1),
        "waiting_false_positives": waiting_fp,
        "waiting_false_positives_per_1000_frames": waiting_fp * 1000 / max(len(rows), 1),
        "transitions": transitions,
        "per_agent": per_agent,
        "per_size": size_stats,
    }
    if argmax_pred is not None:
        result["argmax_accuracy"] = float(np.mean(argmax_pred == y))
        result["selective_accuracy_at_065"] = (
            float(np.mean(argmax_pred[pred >= 0] == y[pred >= 0])) if np.any(pred >= 0) else None
        )
    if confidence is not None:
        result["confidence_p50"] = float(np.median(confidence))
    return result


def metrics(rows, probs):
    argmax_pred = probs.argmax(axis=1)
    confidence = probs.max(axis=1)
    pred = argmax_pred.copy()
    pred[confidence < 0.65] = -1
    return summarize_predictions(rows, pred, argmax_pred, confidence)


def baseline_metrics(rows, field):
    map_names = {"ML Quiet": 0, "ML Run": 1, "ML Wait": 2}
    pred = np.asarray([map_names.get(r.get(field), -1) for r in rows], dtype=np.int64)
    return summarize_predictions(rows, pred)

def dataset_summary(rows):
    sizes = Counter(
        f"{r['size'][0]}x{r['size'][1]}"
        for r in rows if isinstance(r.get("size"), list) and len(r["size"]) == 2
    )
    return {
        "frames": len(rows),
        "sessions": len({session_key(r) for r in rows}),
        "agents": dict(Counter(r["agent"] for r in rows)),
        "labels": dict(Counter(r["label"] for r in rows)),
        "dimension_unique": len(sizes),
        "top_dimensions": dict(sizes.most_common(12)),
        "files": dict(Counter(Path(r["file"]).name for r in rows)),
    }


def benchmark_forward(model, x):
    if len(x) == 0:
        return None
    sample = x[:min(64, len(x))]
    for _ in range(10):
        classifier_probs(model, sample[:1])
    latency = []
    for row in sample:
        start = time.perf_counter_ns()
        classifier_probs(model, row[None, :])
        latency.append((time.perf_counter_ns() - start) / 1000.0)
    batch_repeats = 20
    start = time.perf_counter()
    for _ in range(batch_repeats):
        classifier_probs(model, sample)
    elapsed = time.perf_counter() - start
    return {
        "python_batch1_p50_us": float(np.percentile(latency, 50)),
        "python_batch1_p95_us": float(np.percentile(latency, 95)),
        "python_batch_fps": float(batch_repeats * len(sample) / max(elapsed, 1e-9)),
        "note": "NumPy CPU microbenchmark; excludes screen parsing and feature extraction.",
    }


def rust_timing_summary(rows, profile="unknown"):
    values = [r.get("ns") for r in rows if isinstance(r.get("ns"), list) and len(r["ns"]) == 3]
    if not values:
        return None
    a = np.asarray(values, dtype=np.float64)
    def stat(col):
        return {
            "p50_us": float(np.percentile(a[:, col], 50) / 1000.0),
            "p95_us": float(np.percentile(a[:, col], 95) / 1000.0),
            "mean_us": float(a[:, col].mean() / 1000.0),
        }
    return {
        "frames": len(values),
        "sequence_history": stat(0),
        "temporal_history": stat(1),
        "rows_extraction": stat(2),
        "profile": profile,
        "note": "Measured in the Rust replay harness; this is the named build profile.",
    }


def run(args):
    train_rows = read_jsonl(args.train)
    val_rows = read_jsonl(args.validation)
    stress_rows = read_jsonl(args.stress)
    menu_rows = read_jsonl(args.menu_stress) if args.menu_stress.exists() else []
    if not train_rows or not val_rows or not stress_rows:
        raise ValueError("train, validation and stress datasets must all be non-empty")

    xraw_train, xman_train, ytrain = prepare(train_rows)
    xraw_val, xman_val, _ = prepare(val_rows)
    xraw_stress, xman_stress, _ = prepare(stress_rows)
    droid_v2_indices = np.asarray([i for i, r in enumerate(stress_rows) if "droid-qs2" in r["file"]], dtype=np.int64)
    droid_v3_indices = np.asarray([i for i, r in enumerate(stress_rows) if "droid-qs3" in r["file"]], dtype=np.int64)
    grok_indices = np.asarray([i for i, r in enumerate(stress_rows) if "sequence-grok" in r["file"]], dtype=np.int64)
    droid_v2_rows = [stress_rows[i] for i in droid_v2_indices]
    droid_v3_rows = [stress_rows[i] for i in droid_v3_indices]
    grok_rows = [stress_rows[i] for i in grok_indices]
    if menu_rows:
        xraw_menu, xman_menu, _ = prepare(menu_rows)
    else:
        xraw_menu = xman_menu = None

    weights = source_balanced_weights(train_rows, ytrain)
    manual_sets = [xman_train, xman_val, xman_stress]
    if menu_rows:
        manual_sets.append(xman_menu)
    standardized, _ = standardize_train(*manual_sets)
    xman_train_s, xman_val_s, xman_stress_s = standardized[:3]
    xman_menu_s = standardized[3] if menu_rows else None

    xscreen_train = bundled_screen_mlp_features(train_rows)
    xscreen_val = bundled_screen_mlp_features(val_rows)
    xscreen_stress = bundled_screen_mlp_features(stress_rows)
    xscreen_menu = bundled_screen_mlp_features(menu_rows) if menu_rows else None

    val_summary = dataset_summary(val_rows)
    val_sizes = Counter(
        f"{r['size'][0]}x{r['size'][1]}"
        for r in val_rows if isinstance(r.get("size"), list) and len(r["size"]) == 2
    )
    val_summary["dimension_unique"] = len(val_sizes)
    val_summary["top_dimensions"] = dict(val_sizes.most_common(12))

    data = {
        "train": dataset_summary(train_rows),
        "validation": val_summary,
        "droid_and_grok_stress": dataset_summary(stress_rows),
        "droid_v2_stress": dataset_summary(droid_v2_rows),
        "droid_v3_stress": dataset_summary(droid_v3_rows),
        "grok_stress": dataset_summary(grok_rows),
        "unseen_menu_stress": dataset_summary(menu_rows) if menu_rows else None,
        "train_label_weights": {
            name: float(np.sum(weights[ytrain == cls]))
            for cls, name in enumerate(NAMES)
        },
        "droid_excluded_from_training": not any(
            "droid" in Path(r["file"]).name.lower() for r in train_rows
        ),
    }
    print("DATA", json.dumps(data, ensure_ascii=False), flush=True)

    results = {"data": data, "seeds": {}}
    for seed in args.seeds:
        print("SEED", seed, flush=True)
        seed_results = {}

        datasets = {
            "A_raw_supervised": (
                xraw_train, xraw_val, xraw_stress, xraw_menu, 32
            ),
            "B_manual_supervised": (
                xman_train_s, xman_val_s, xman_stress_s, xman_menu_s, 24
            ),
            "C_hybrid_supervised": (
                np.concatenate([xraw_train, xman_train_s], axis=1),
                np.concatenate([xraw_val, xman_val_s], axis=1),
                np.concatenate([xraw_stress, xman_stress_s], axis=1),
                np.concatenate([xraw_menu, xman_menu_s], axis=1) if menu_rows else None,
                32
            ),
            "C2_existing_screen_mlp_transfer": (
                np.concatenate([xscreen_train, xman_train_s], axis=1),
                np.concatenate([xscreen_val, xman_val_s], axis=1),
                np.concatenate([xscreen_stress, xman_stress_s], axis=1),
                np.concatenate([xscreen_menu, xman_menu_s], axis=1) if menu_rows else None,
                24
            ),
        }

        for name, (xt, xv, xs, xm, hidden) in datasets.items():
            start = time.perf_counter()
            model = fit_classifier(xt, ytrain, weights, hidden=hidden,
                                   epochs=args.epochs, seed=seed)
            train_ms = (time.perf_counter() - start) * 1000
            pv, ps = classifier_probs(model, xv), classifier_probs(model, xs)
            entry = {
                "validation": metrics(val_rows, pv),
                "droid_v2_stress": metrics(droid_v2_rows, ps[droid_v2_indices]),
                "droid_v3_stress": metrics(droid_v3_rows, ps[droid_v3_indices]),
                "grok_stress": metrics(grok_rows, ps[grok_indices]),
                "train_ms": train_ms,
                "inference": benchmark_forward(model, xv),
                "parameters": sum(v.size for v in model.values()) +
                              (131121 if name == "C2_existing_screen_mlp_transfer" else 0),
            }
            if menu_rows and xm is not None:
                entry["unseen_menu_stress"] = metrics(menu_rows, classifier_probs(model, xm))
            seed_results[name] = entry
            print("MODEL", name, json.dumps(entry, ensure_ascii=False), flush=True)

        # D0: masked denoising / masked modeling, with no labels in pretraining.
        masked_start = time.perf_counter()
        masked_encoder = masked_pretrain(
            xraw_train, epochs=args.masked_epochs, seed=seed + 50
        )
        mztrain = masked_encoder_output(masked_encoder, xraw_train)
        mzval = masked_encoder_output(masked_encoder, xraw_val)
        mzstress = masked_encoder_output(masked_encoder, xraw_stress)
        mzmenu = masked_encoder_output(masked_encoder, xraw_menu) if menu_rows else None
        masked_pretrain_ms = (time.perf_counter() - masked_start) * 1000
        masked_train = np.concatenate([mztrain, xman_train_s], axis=1)
        masked_val = np.concatenate([mzval, xman_val_s], axis=1)
        masked_stress = np.concatenate([mzstress, xman_stress_s], axis=1)
        masked_menu = np.concatenate([mzmenu, xman_menu_s], axis=1) if menu_rows else None
        masked_fit_start = time.perf_counter()
        masked_model = fit_classifier(
            masked_train, ytrain, weights, hidden=32,
            epochs=args.epochs, seed=seed + 75
        )
        masked_fit_ms = (time.perf_counter() - masked_fit_start) * 1000
        masked_val_probs = classifier_probs(masked_model, masked_val)
        masked_stress_probs = classifier_probs(masked_model, masked_stress)
        masked_entry = {
            "validation": metrics(val_rows, masked_val_probs),
            "droid_v2_stress": metrics(droid_v2_rows, masked_stress_probs[droid_v2_indices]),
            "droid_v3_stress": metrics(droid_v3_rows, masked_stress_probs[droid_v3_indices]),
            "grok_stress": metrics(grok_rows, masked_stress_probs[grok_indices]),
            "unseen_menu_stress": metrics(menu_rows, classifier_probs(masked_model, masked_menu))
                                  if menu_rows else None,
            "pretrain_ms": masked_pretrain_ms,
            "supervised_fit_ms": masked_fit_ms,
            "inference": benchmark_forward(masked_model, masked_val),
            "parameters": masked_encoder["w"].size + masked_encoder["b"].size +
                          sum(v.size for v in masked_model.values()),
            "pretraining_parameters": sum(v.size for v in masked_encoder.values()),
        }
        seed_results["D0_masked_modeling"] = masked_entry
        print("MODEL D0_masked_modeling", json.dumps(masked_entry, ensure_ascii=False), flush=True)

        # D1: TS2Vec-inspired temporal contrastive pretraining; no labels in encoder.
        pairs = make_temporal_pairs(xraw_train, train_rows)
        ssl_start = time.perf_counter()
        encoder = contrastive_pretrain(
            xraw_train, pairs, epochs=args.pretrain_epochs, seed=seed
        )
        ztrain = encoder_output(encoder, xraw_train)
        zval = encoder_output(encoder, xraw_val)
        zstress = encoder_output(encoder, xraw_stress)
        zmenu = encoder_output(encoder, xraw_menu) if menu_rows else None
        ssl_ms = (time.perf_counter() - ssl_start) * 1000
        dts_train = np.concatenate([ztrain, xman_train_s], axis=1)
        dts_val = np.concatenate([zval, xman_val_s], axis=1)
        dts_stress = np.concatenate([zstress, xman_stress_s], axis=1)
        dts_menu = np.concatenate([zmenu, xman_menu_s], axis=1) if menu_rows else None
        dts_fit_start = time.perf_counter()
        dts_model = fit_classifier(
            dts_train, ytrain, weights, hidden=32,
            epochs=args.epochs, seed=seed + 100
        )
        dts_fit_ms = (time.perf_counter() - dts_fit_start) * 1000
        dts_val_probs = classifier_probs(dts_model, dts_val)
        dts_stress_probs = classifier_probs(dts_model, dts_stress)
        dts_entry = {
            "validation": metrics(val_rows, dts_val_probs),
            "droid_v2_stress": metrics(droid_v2_rows, dts_stress_probs[droid_v2_indices]),
            "droid_v3_stress": metrics(droid_v3_rows, dts_stress_probs[droid_v3_indices]),
            "grok_stress": metrics(grok_rows, dts_stress_probs[grok_indices]),
            "unseen_menu_stress": metrics(menu_rows, classifier_probs(dts_model, dts_menu))
                                  if menu_rows else None,
            "pretrain_ms": ssl_ms,
            "supervised_fit_ms": dts_fit_ms,
            "inference": benchmark_forward(dts_model, dts_val),
            "parameters": sum(v.size for v in encoder.values()) +
                          sum(v.size for v in dts_model.values()),
        }
        seed_results["D1_temporal_contrastive"] = dts_entry
        print("MODEL D1_temporal_contrastive", json.dumps(dts_entry, ensure_ascii=False), flush=True)

        # D2: JEPA-inspired future-latent prediction with an EMA target encoder.
        pred_start = time.perf_counter()
        future_encoder, predictor = future_latent_pretrain(
            xraw_train, train_rows, epochs=args.predictor_epochs, seed=seed + 200
        )
        ftrain = encoder_output(future_encoder, xraw_train)
        fval = encoder_output(future_encoder, xraw_val)
        fstress = encoder_output(future_encoder, xraw_stress)
        fmenu = encoder_output(future_encoder, xraw_menu) if menu_rows else None
        jtrain = temporal_features(ftrain, xman_train_s, train_rows, predictor)
        jval = temporal_features(fval, xman_val_s, val_rows, predictor)
        jstress = temporal_features(fstress, xman_stress_s, stress_rows, predictor)
        jmenu = temporal_features(fmenu, xman_menu_s, menu_rows, predictor) if menu_rows else None
        jepa_fit_start = time.perf_counter()
        jepa_model = fit_classifier(
            jtrain, ytrain, weights, hidden=32,
            epochs=args.epochs, seed=seed + 300
        )
        jepa_fit_ms = (time.perf_counter() - jepa_fit_start) * 1000
        jval_probs = classifier_probs(jepa_model, jval)
        jstress_probs = classifier_probs(jepa_model, jstress)
        jepa_entry = {
            "validation": metrics(val_rows, jval_probs),
            "droid_v2_stress": metrics(droid_v2_rows, jstress_probs[droid_v2_indices]),
            "droid_v3_stress": metrics(droid_v3_rows, jstress_probs[droid_v3_indices]),
            "grok_stress": metrics(grok_rows, jstress_probs[grok_indices]),
            "unseen_menu_stress": metrics(menu_rows, classifier_probs(jepa_model, jmenu))
                                  if menu_rows else None,
            "pretrain_ms": (jepa_fit_start - pred_start) * 1000,
            "predictor_and_fit_ms": (time.perf_counter() - pred_start) * 1000,
            "supervised_fit_ms": jepa_fit_ms,
            "inference": benchmark_forward(jepa_model, jval),
            "parameters": sum(v.size for v in future_encoder.values()) +
                          sum(v.size for v in predictor.values()) +
                          sum(v.size for v in jepa_model.values()),
        }
        seed_results["D2_future_latent_prediction"] = jepa_entry
        print("MODEL D2_future_latent_prediction", json.dumps(jepa_entry, ensure_ascii=False), flush=True)

        results["seeds"][str(seed)] = seed_results

    results["baseline"] = {
        field: baseline_metrics(val_rows, field)
        for field in ("single", "baseline", "sequence", "combined")
    }
    results["stress_baseline"] = {
        "droid_v2": {
            field: baseline_metrics(droid_v2_rows, field)
            for field in ("single", "baseline", "sequence", "combined")
        },
        "droid_v3": {
            field: baseline_metrics(droid_v3_rows, field)
            for field in ("single", "baseline", "sequence", "combined")
        },
        "grok": {
            field: baseline_metrics(grok_rows, field)
            for field in ("single", "baseline", "sequence", "combined")
        },
        "unseen_menu": {
            field: baseline_metrics(menu_rows, field)
            for field in ("single", "baseline", "sequence", "combined")
        } if menu_rows else None,
    }
    results["rust_replay_timing"] = {
        "validation": rust_timing_summary(val_rows, args.rust_profile),
        "droid_v2_stress": rust_timing_summary(droid_v2_rows, args.rust_profile),
        "droid_v3_stress": rust_timing_summary(droid_v3_rows, args.rust_profile),
        "grok_stress": rust_timing_summary(grok_rows, args.rust_profile),
        "unseen_menu_stress": rust_timing_summary(menu_rows, args.rust_profile) if menu_rows else None,
    }
    output = Path(args.report)
    output.write_text(json.dumps(results, ensure_ascii=False, indent=2) + "\n")
    print("BASELINE", json.dumps(results["baseline"], ensure_ascii=False), flush=True)
    print("STRESS_BASELINE", json.dumps(results["stress_baseline"], ensure_ascii=False), flush=True)
    print("RUST_TIMING", json.dumps(results["rust_replay_timing"], ensure_ascii=False), flush=True)
    print("REPORT", output, output.stat().st_size, flush=True)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--train", type=Path, default=Path("target/repr-train-raw.jsonl"))
    parser.add_argument("--validation", type=Path, default=Path("target/repr-val-raw.jsonl"))
    parser.add_argument("--stress", type=Path, default=Path("target/repr-stress-baseline.jsonl"))
    parser.add_argument("--menu-stress", type=Path, default=Path("target/repr-menu-stress.jsonl"))
    parser.add_argument("--rust-profile", default="debug")
    parser.add_argument("--report", type=Path, default=Path("target/terminal-repr-experiment-report.json"))
    parser.add_argument("--seeds", type=int, nargs="+", default=[7, 17, 29])
    parser.add_argument("--epochs", type=int, default=60)
    parser.add_argument("--pretrain-epochs", type=int, default=24)
    parser.add_argument("--masked-epochs", type=int, default=24)
    parser.add_argument("--predictor-epochs", type=int, default=60)
    args = parser.parse_args()
    run(args)


if __name__ == "__main__":
    main()
