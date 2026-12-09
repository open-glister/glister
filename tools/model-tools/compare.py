#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 AnnoyingTechnology
"""Does a smaller theme model decide as the shipped one does? (issue #80)

    compare.py --worker BIN --images DIR --work DIR REFERENCE.onnx CANDIDATE.onnx...

DIR of images holds one folder for each label (Caltech-101's
`101_ObjectCategories`); the folder `BACKGROUND_Google` is no label. Every
model describes every image through `glister-themes-worker`: Glister's own
decoding and preprocessing, and the system's ONNX Runtime. The vectors are
kept in the work folder (`NAME.npy`), so a model is run once: a work folder
belongs to one set of images and one file for each name. Name a model
twice (`again=REFERENCE.onnx`) to measure what two runs of one model differ
by.

A simulated tag is three images of a label; the others are its candidates,
scored as Glister does: the mean of the three similarities, offered from 0.7,
the 200 most alike first, on vectors kept in 8 bits a value.
"""
import argparse
import json
import subprocess
import threading
import time
from pathlib import Path

import numpy as np

VALUES = 384
MIN_SIMILARITY = 0.7
MAX_SUGGESTIONS = 200
EXAMPLES = 3
DRAWS = 5  # simulated tags for each label
NO_LABEL = "BACKGROUND_Google"


def run(worker, model, thumbnails, threads, images):
    """The vector of each image (zeros where it has none), the seconds it
    took and the worker's peak memory in MB; nothing if the worker cannot
    run the model."""
    process = subprocess.Popen(
        [worker, "--model", model, "--thumbnails", thumbnails, "--threads", str(threads)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
    )

    def ask():
        try:
            for index, image in enumerate(images):
                request = {"id": index, "path": list(bytes(image)), "key": f"image-{index}", "video": False}
                process.stdin.write((json.dumps(request) + "\n").encode())
            process.stdin.flush()
        except BrokenPipeError:
            pass  # the worker is gone: the reader sees its output end

    start = time.perf_counter()
    threading.Thread(target=ask, daemon=True).start()
    vectors = np.zeros((len(images), VALUES), np.float32)
    for _ in images:
        line = process.stdout.readline()
        if not line:
            return None
        answer = json.loads(line)
        theme = answer["theme"]
        if isinstance(theme, dict) and len(theme.get("vectors", [])) == 1:
            vectors[answer["id"]] = theme["vectors"][0]
    seconds = time.perf_counter() - start
    status = Path(f"/proc/{process.pid}/status").read_text()
    peak = next(int(line.split()[1]) for line in status.splitlines() if line.startswith("VmHWM")) / 1024
    process.stdin.close()
    process.wait()
    return vectors, seconds, peak


def unit(vectors):
    vectors = vectors.astype(np.float64)
    return vectors / np.linalg.norm(vectors, axis=1, keepdims=True)


def stored(vectors):
    """As the library keeps them: 8 bits a value, the largest at 127."""
    largest = np.abs(vectors).max(axis=1, keepdims=True)
    kept = np.round(vectors / np.where(largest > 0, largest, 1) * 127)
    length = np.linalg.norm(kept, axis=1, keepdims=True)
    return (kept / np.where(length > 0, length, 1)).astype(np.float32)


def ranks(scores):
    order = np.argsort(scores, kind="stable")
    rank = np.empty(len(scores))
    rank[order] = np.arange(len(scores))
    return rank


def offered(scores):
    """The candidates Glister would list, most alike first."""
    order = np.argsort(-scores, kind="stable")
    return order[scores[order] >= MIN_SIMILARITY][:MAX_SUGGESTIONS]


def compare(reference, candidate, tags):
    """Measures of `candidate` against `reference` over the simulated tags."""
    total = dict(pairs=0, offered_reference=0, offered_candidate=0, changed=0, same_list=0, same_set=0)
    correlation, shift = [], []
    for examples in tags:
        others = np.ones(len(reference), bool)
        others[examples] = False
        a = (reference[others] @ reference[examples].T).mean(axis=1)
        b = (candidate[others] @ candidate[examples].T).mean(axis=1)
        total["pairs"] += len(a)
        total["offered_reference"] += int((a >= MIN_SIMILARITY).sum())
        total["offered_candidate"] += int((b >= MIN_SIMILARITY).sum())
        total["changed"] += int(((a >= MIN_SIMILARITY) != (b >= MIN_SIMILARITY)).sum())
        list_a, list_b = offered(a), offered(b)
        total["same_list"] += int(np.array_equal(list_a, list_b))
        total["same_set"] += int(set(list_a) == set(list_b))
        correlation.append(np.corrcoef(ranks(a), ranks(b))[0, 1])
        shift.append(np.abs(a - b).max())
    return total, min(correlation), max(shift)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--worker", required=True)
    parser.add_argument("--images", required=True, type=Path)
    parser.add_argument("--work", required=True, type=Path)
    parser.add_argument("--threads", type=int, default=8)
    parser.add_argument("--each", type=int, help="only the first images of each folder")
    parser.add_argument("models", nargs="+", help="[NAME=]FILE.onnx, the reference first")
    arguments = parser.parse_args()

    images = [
        image
        for folder in sorted(arguments.images.iterdir())
        for image in sorted(folder.glob("*.jpg"))[: arguments.each]
    ]
    labels = np.array([image.parent.name for image in images])
    arguments.work.mkdir(parents=True, exist_ok=True)
    thumbnails = arguments.work / "thumbnails"

    described = {}
    for model in arguments.models:
        name, _, path = model.rpartition("=")
        name = name or Path(path).stem
        kept = arguments.work / f"{name}.npy"
        if kept.exists():
            described[name] = np.load(kept)
            continue
        ran = run(arguments.worker, path, thumbnails, arguments.threads, images)
        if ran is None:
            if not described:
                parser.error(f"the worker cannot run the reference, {path}")
            print(f"{name}: the worker cannot run it", flush=True)
            continue
        vectors, seconds, peak = ran
        np.save(kept, vectors)
        described[name] = vectors
        print(
            f"{name}: {Path(path).stat().st_size / 1e6:.1f} MB, {seconds * 1000 / len(images):.2f} ms an image "
            f"on {arguments.threads} threads (loading included), peak memory {peak:.0f} MB",
            flush=True,
        )

    (reference_name, reference), *candidates = described.items()
    has = np.abs(reference).sum(axis=1) > 0
    rng = np.random.default_rng(80)
    tags = [
        rng.choice(np.flatnonzero(has & (labels == label)), EXAMPLES, replace=False)
        for label in sorted(set(labels) - {NO_LABEL})
        for _ in range(DRAWS)
    ]
    print(f"\n{int(has.sum())} of {len(images)} images described, {len(tags)} simulated tags; reference: {reference_name}")
    for name, candidate in candidates:
        both = has & (np.abs(candidate).sum(axis=1) > 0)
        cosine = np.sort(np.einsum("ij,ij->i", unit(reference[both]), unit(candidate[both])))
        print(f"\n{name} ({int(both.sum())} images described by both)")
        print(
            f"  same image, cosine to the reference: minimum {cosine[0]:.7f}, "
            f"0.1 % {cosine[int(0.001 * (len(cosine) - 1))]:.7f}, median {cosine[len(cosine) // 2]:.7f}"
        )
        for form, a, b in (("as computed", reference, candidate), ("as stored", stored(reference), stored(candidate))):
            total, correlation, shift = compare(a, b, tags)
            print(
                f"  {form}: offered {total['offered_reference']} by the reference, {total['offered_candidate']} by this one, "
                f"{total['changed']} of {total['pairs']} change side at {MIN_SIMILARITY}; "
                f"same suggestions for {total['same_set']} tags, in the same order for {total['same_list']} of {len(tags)}; "
                f"worst rank correlation {correlation:.6f}, largest score shift {shift:.6f}"
            )


if __name__ == "__main__":
    main()
