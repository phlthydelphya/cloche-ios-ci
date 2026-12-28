# The person mask's model

`selfie_segmenter_landscape.onnx` is MediaPipe's selfie segmenter (landscape, 256×144), the
same model the web app's camera effects load from
`client/public/vendor/obscura/vendor/models/selfie_segmenter_landscape.tflite`
(sha256 `490e9ea734313e0de10fa0cd9e3c6133e36ea4db2b7a49bde9ef019f72796b8e`), by Google,
under the Apache License 2.0 (`LICENSE-MediaPipe-Apache-2.0.txt`).

Changed from the original: converted from TFLite to ONNX by `../tools/tflite_to_onnx.py`, its
layers rewritten one for one in NCHW, its float16 weights widened to float32, and MediaPipe's
custom `Convolution2DTransposeBias` written as ONNX `ConvTranspose` with its bias. On the same
picture its output matches MediaPipe's own (Python `mediapipe` 1.4.0, `ImageSegmenter`) to
within 0.00003.

To make it again:

    pip install tflite onnx numpy
    python3 tools/tflite_to_onnx.py selfie_segmenter_landscape.tflite model/selfie_segmenter_landscape.onnx
