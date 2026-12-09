#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 AnnoyingTechnology
"""Smaller copies of an ONNX model, for issue #80: same graph, weights kept
in fewer bits and widened back to 32-bit floats where they are used, so the
computation stays in fp32.

    shrink_weights.py MODEL.onnx OUTPUT_DIR

Writes, beside each other:
  f16.onnx       every large weight tensor as 16-bit floats (Cast)
  w8.onnx        MatMul weights as 8-bit integers, one scale for each output
                 column (DequantizeLinear); the other weights in fp32
  w8-f16.onnx    the same, the other large weights as 16-bit floats
  dynamic8.onnx  ONNX Runtime's dynamic quantisation of the MatMul nodes
                 (integer arithmetic; its ConvInteger does not load)

Run with the interpreter of `tools/model-tools/setup.sh`.
"""
import sys
from pathlib import Path

import numpy as np
import onnx
from onnx import TensorProto, helper, numpy_helper

LARGE = 1024  # values: smaller tensors (biases, norms) stay as they are


def matmul_weights(model):
    """Names of the matrices that are the second input of a MatMul."""
    initializers = {t.name for t in model.graph.initializer if len(t.dims) == 2}
    return {n.input[1] for n in model.graph.node if n.op_type == "MatMul" and n.input[1] in initializers}


def shrink(model, as_int8=frozenset(), as_f16=True):
    """`model` with its large float weights stored smaller and widened by a
    node placed before every other."""
    model = onnx.ModelProto.FromString(model.SerializeToString())
    graph, kept, widen = model.graph, [], []
    for tensor in graph.initializer:
        values = numpy_helper.to_array(tensor)
        large = tensor.data_type == TensorProto.FLOAT and values.size >= LARGE
        if large and tensor.name in as_int8:
            # One scale for each output column: the largest weight at 127.
            scale = np.abs(values).max(axis=0) / 127.0
            scale[scale == 0] = 1.0
            stored = np.clip(np.round(values / scale), -127, 127).astype(np.int8)
            names = [tensor.name + suffix for suffix in ("_w8", "_scale", "_zero")]
            kept += [
                numpy_helper.from_array(stored, names[0]),
                numpy_helper.from_array(scale.astype(np.float32), names[1]),
                numpy_helper.from_array(np.zeros(scale.shape, np.int8), names[2]),
            ]
            widen.append(helper.make_node("DequantizeLinear", names, [tensor.name], axis=1))
        elif large and as_f16:
            kept.append(numpy_helper.from_array(values.astype(np.float16), tensor.name + "_f16"))
            widen.append(helper.make_node("Cast", [tensor.name + "_f16"], [tensor.name], to=TensorProto.FLOAT))
        else:
            kept.append(tensor)
    # Older models list their weights among the graph's inputs too: a
    # weight that a node now produces is no input.
    widened = {node.output[0] for node in widen}
    inputs = [value for value in graph.input if value.name not in widened]
    del graph.input[:]
    graph.input.extend(inputs)
    nodes = widen + list(graph.node)
    del graph.initializer[:]
    graph.initializer.extend(kept)
    del graph.node[:]
    graph.node.extend(nodes)
    onnx.checker.check_model(model)
    return model


def main():
    source, out = Path(sys.argv[1]), Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    model = onnx.load(source)
    weights = matmul_weights(model)
    made = {
        "f16": shrink(model),
        "w8": shrink(model, as_int8=weights, as_f16=False),
        "w8-f16": shrink(model, as_int8=weights),
    }
    for name, candidate in made.items():
        onnx.save(candidate, out / f"{name}.onnx")
    from onnxruntime.quantization import QuantType, quantize_dynamic

    quantize_dynamic(source, out / "dynamic8.onnx", weight_type=QuantType.QInt8, op_types_to_quantize=["MatMul"])
    print(f"{source.name}: {source.stat().st_size / 1e6:.1f} MB")
    for path in sorted(out.glob("*.onnx")):
        print(f"  {path.name}: {path.stat().st_size / 1e6:.1f} MB")


if __name__ == "__main__":
    main()
