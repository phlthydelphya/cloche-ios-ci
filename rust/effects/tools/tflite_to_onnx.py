"""Converts MediaPipe's selfie_segmenter_landscape.tflite to ONNX, in NCHW, for tract.

The model's ops are rewritten one for one; its float16 weights are widened to float32.
MediaPipe's custom Convolution2DTransposeBias becomes ConvTranspose with its bias.
Input: "image", 1x3x144x256 RGB in 0..1. Output: "mask", 1x1x144x256, the chance each
pixel is background (the model's segment_back).
"""
import sys
import numpy as np
import onnx
from onnx import helper, numpy_helper, TensorProto
import tflite

src, dst = sys.argv[1], sys.argv[2]
buf = open(src, 'rb').read()
m = tflite.Model.GetRootAsModel(buf, 0)
g = m.Subgraphs(0)
OPS = {v: k for k, v in tflite.BuiltinOperator.__dict__.items() if not k.startswith('_')}
NP = {tflite.TensorType.FLOAT32: np.float32, tflite.TensorType.FLOAT16: np.float16,
      tflite.TensorType.INT32: np.int32}

def const(t):
    tensor = g.Tensors(t)
    b = m.Buffers(tensor.Buffer())
    if b.DataLength() == 0:
        return None
    shape = tensor.ShapeAsNumpy().tolist() if tensor.ShapeLength() else []
    return np.frombuffer(b.DataAsNumpy().tobytes(), dtype=NP[tensor.Type()]).reshape(shape)

consts = {}   # tflite tensor -> numpy value (NHWC as stored)
names = {}    # tflite tensor -> onnx name of an NCHW (or broadcast-ready) value
nodes, inits = [], []
count = [0]

def fresh(base):
    count[0] += 1
    return f"{base}_{count[0]}"

def init(value, base):
    name = fresh(base)
    inits.append(numpy_helper.from_array(np.ascontiguousarray(value), name))
    return name

def node(op, inputs, **attrs):
    out = fresh(op.lower())
    nodes.append(helper.make_node(op, inputs, [out], **attrs))
    return out

def act(x, code):
    if code == 0:
        return x
    if code == 1:
        return node('Relu', [x])
    fail(f"activation {code}")

def fail(why):
    raise SystemExit(why)

def value(t):
    if t in names:
        return names[t]
    c = consts.get(t)
    if c is None:
        c = const(t)
        if c is None:
            fail(f"tensor {t} has no value")
    c = c.astype(np.float32)
    if c.ndim == 4:
        c = c.transpose(0, 3, 1, 2)
    elif c.ndim == 1 and c.size > 1:
        c = c.reshape(1, -1, 1, 1)
    names[t] = init(c, 'c')
    return names[t]

def same_pads(size, k, s):
    out = -(-size // s)
    total = max((out - 1) * s + k - size, 0)
    return total // 2, total - total // 2

def shape(t):
    return g.Tensors(t).ShapeAsNumpy().tolist()

inp = g.Inputs(0)
names[inp] = 'image'
for i in range(g.OperatorsLength()):
    op = g.Operators(i)
    code = m.OperatorCodes(op.OpcodeIndex())
    kind = OPS[max(code.BuiltinCode(), code.DeprecatedBuiltinCode())]
    ins = op.InputsAsNumpy().tolist()
    out = op.OutputsAsNumpy()[0]
    opts = op.BuiltinOptions()
    if kind == 'DEQUANTIZE':
        consts[out] = const(ins[0]).astype(np.float32)
        continue
    if kind in ('CONV_2D', 'DEPTHWISE_CONV_2D'):
        o = (tflite.Conv2DOptions if kind == 'CONV_2D' else tflite.DepthwiseConv2DOptions)()
        o.Init(opts.Bytes, opts.Pos)
        w = consts.get(ins[1], None)
        w = const(ins[1]).astype(np.float32) if w is None else w
        b = consts.get(ins[2], None)
        b = const(ins[2]).astype(np.float32) if b is None else b
        if kind == 'CONV_2D':
            weight, group = w.transpose(0, 3, 1, 2), 1
        else:
            if o.DepthMultiplier() != 1:
                fail('depth multiplier')
            weight, group = w.transpose(3, 0, 1, 2), w.shape[3]
        n, h, wd, c = shape(ins[0])
        kh, kw = weight.shape[2], weight.shape[3]
        sh, sw = o.StrideH(), o.StrideW()
        if o.DilationHFactor() != 1 or o.DilationWFactor() != 1:
            fail('dilation')
        if o.Padding() == tflite.Padding.SAME:
            (t0, t1), (l0, l1) = same_pads(h, kh, sh), same_pads(wd, kw, sw)
        else:
            t0 = t1 = l0 = l1 = 0
        y = node('Conv', [value(ins[0]), init(weight, 'w'), init(b, 'b')],
                 kernel_shape=[kh, kw], strides=[sh, sw], pads=[t0, l0, t1, l1], group=group)
        names[out] = act(y, o.FusedActivationFunction())
    elif kind in ('ADD', 'MUL'):
        o = (tflite.AddOptions if kind == 'ADD' else tflite.MulOptions)()
        o.Init(opts.Bytes, opts.Pos)
        y = node('Add' if kind == 'ADD' else 'Mul', [value(ins[0]), value(ins[1])])
        names[out] = act(y, o.FusedActivationFunction())
    elif kind == 'RELU':
        names[out] = node('Relu', [value(ins[0])])
    elif kind == 'HARD_SWISH':
        names[out] = node('HardSwish', [value(ins[0])])
    elif kind == 'LOGISTIC':
        names[out] = node('Sigmoid', [value(ins[0])])
    elif kind == 'MEAN':
        o = tflite.ReducerOptions()
        o.Init(opts.Bytes, opts.Pos)
        axes = const(ins[1]).tolist()
        if sorted(axes) != [1, 2] or not o.KeepDims():
            fail(f'mean over {axes}')
        names[out] = node('ReduceMean', [value(ins[0])], axes=[2, 3], keepdims=1)
    elif kind == 'RESIZE_BILINEAR':
        o = tflite.ResizeBilinearOptions()
        o.Init(opts.Bytes, opts.Pos)
        size = const(ins[1]).tolist()
        n, h, w, c = shape(ins[0])
        if o.AlignCorners():
            mode = 'align_corners'
        elif o.HalfPixelCenters():
            mode = 'half_pixel'
        else:
            mode = 'asymmetric'
        names[out] = node('Resize', [value(ins[0]), '', '', init(np.array([n, c, size[0], size[1]], np.int64), 'size')],
                          mode='linear', coordinate_transformation_mode=mode)
    elif kind == 'CUSTOM' and code.CustomCode() == b'Convolution2DTransposeBias':
        params = np.frombuffer(op.CustomOptionsAsNumpy().tobytes(), np.int32).tolist()
        padding, sw, sh = params
        w = consts.get(ins[1], None)
        w = const(ins[1]).astype(np.float32) if w is None else w
        b = consts.get(ins[2], None)
        b = const(ins[2]).astype(np.float32) if b is None else b
        # TFLite [O, H, W, I] -> ONNX ConvTranspose [I, O, H, W]
        weight = w.transpose(3, 0, 1, 2)
        n, h, wd, c = shape(ins[0])
        _, oh, ow, _ = shape(out)
        kh, kw = weight.shape[2], weight.shape[3]
        th, tw = (h - 1) * sh + kh - oh, (wd - 1) * sw + kw - ow
        names[out] = node('ConvTranspose', [value(ins[0]), init(weight, 'w'), init(b, 'b')],
                          kernel_shape=[kh, kw], strides=[sh, sw],
                          pads=[th // 2, tw // 2, th - th // 2, tw - tw // 2])
    else:
        fail(f'unsupported {kind}')

last = names[g.Outputs(0)]
nodes.append(helper.make_node('Identity', [last], ['mask']))
graph = helper.make_graph(
    nodes, 'selfie_segmenter_landscape',
    [helper.make_tensor_value_info('image', TensorProto.FLOAT, [1, 3, 144, 256])],
    [helper.make_tensor_value_info('mask', TensorProto.FLOAT, [1, 1, 144, 256])],
    inits)
model = helper.make_model(graph, opset_imports=[helper.make_opsetid('', 17)], producer_name='tflite_to_onnx.py', ir_version=8)
onnx.checker.check_model(model)
onnx.save(model, dst)
print('wrote', dst, sum(i.raw_data.__len__() for i in inits), 'bytes of weights')
