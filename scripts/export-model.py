#!/usr/bin/env python3
"""Makes the model files Kept loads, from the original weights.

    uv run --with onnx --with onnxruntime==1.32.0 --with onnx-ir scripts/export-model.py \
        <model.onnx in full precision> <output directory> [--words]

The linear layers go to 8 bits by blocks of 32, activations stay in full precision;
`--words` also takes the word table to 4 bits. The weights go to `model.onnx.data`, which
ONNX Runtime maps instead of copying: 215 MB in memory instead of 557 for the default
model. Ready-made `int8` files found online are not a substitute: they quantise the
activations too, and their vectors drift (cosine 0.84 to 0.90 with the original).
"""
import os
import sys

# Before onnxruntime is loaded: it tells Microsoft about the machine otherwise.
os.environ["ORT_DISABLE_TELEMETRY"] = "1"

import onnx
from onnx import version_converter
from onnxruntime.quantization.matmul_nbits_quantizer import DefaultWeightOnlyQuantConfig, MatMulNBitsQuantizer


def main() -> None:
    source, out = sys.argv[1], sys.argv[2]
    model = version_converter.convert_version(onnx.load(source), 21)
    linear = DefaultWeightOnlyQuantConfig(block_size=32, is_symmetric=True, accuracy_level=4, bits=8, op_types_to_quantize=("MatMul",))
    quantizer = MatMulNBitsQuantizer(model, algo_config=linear)
    quantizer.process()
    if "--words" in sys.argv:
        words = DefaultWeightOnlyQuantConfig(block_size=32, is_symmetric=True, bits=4, op_types_to_quantize=("Gather",), quant_axes=(("Gather", 1),))
        quantizer = MatMulNBitsQuantizer(quantizer.model.model, algo_config=words)
        quantizer.process()
    os.makedirs(out, exist_ok=True)
    data = os.path.join(out, "model.onnx.data")
    if os.path.exists(data):
        os.remove(data)  # onnx appends to an existing file
    onnx.save_model(quantizer.model.model, os.path.join(out, "model.onnx"), save_as_external_data=True, all_tensors_to_one_file=True, location="model.onnx.data", size_threshold=1024)
    print(f"{out}: {(os.path.getsize(data) + os.path.getsize(os.path.join(out, 'model.onnx'))) >> 20} MB")


main()
