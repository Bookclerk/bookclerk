"""Rebuilds the transcriber plugin's test graphs.

`tiny-encoder.onnx` and `tiny-decoder.onnx` have the inputs and outputs of
a published Parakeet TDT export, at toy sizes: 4 mel bands, encoder frames
of 3 numbers, one encoder frame per 2 feature frames, 5 vocabulary pieces
and a blank, 3 durations and one layer of decoder state 2 numbers wide.

Every weight is a formula of its indexes (see `weight` below), and
`tests/support/tiny_model.rs` holds the same formulas, so a test can work
out what the graphs must give without running any of the plugin's code.

Usage:
    python3 make_fixture.py

Needs `pip install onnx`.
"""

from __future__ import annotations

import pathlib

import onnx
from onnx import TensorProto, helper

MEL_BINS = 4
WIDTH = 3
STRIDE = 2
PIECES = 5
DURATIONS = 3
STATE = 2
LOGITS = PIECES + 1 + DURATIONS


def weight(table: int, row: int, column: int) -> float:
    """Weight `[row, column]` of table number `table`: a multiple of 1/8
    between -1.25 and 1.25, so sums of a few of them are exact."""
    return float((table * 5 + row * 7 + column * 3) % 21 - 10) / 8.0


def table(name: str, number: int, rows: int, columns: int) -> onnx.TensorProto:
    """A weight table as a graph constant."""
    values = [weight(number, row, column) for row in range(rows) for column in range(columns)]
    return helper.make_tensor(name, TensorProto.FLOAT, [rows, columns], values)


def shape(name: str, dims: list[int]) -> onnx.TensorProto:
    """A shape as a graph constant."""
    return helper.make_tensor(name, TensorProto.INT64, [len(dims)], dims)


def save(graph: onnx.GraphProto, file: str) -> None:
    """Checks a graph and writes it beside this script."""
    model = helper.make_model(graph, opset_imports=[helper.make_opsetid("", 18)])
    model.ir_version = 9
    onnx.checker.check_model(model)
    out = pathlib.Path(__file__).resolve().parent / file
    out.write_bytes(model.SerializeToString())


def encoder() -> None:
    """Writes the encoder: a matrix product per feature frame, then every
    second frame."""
    nodes = [
        helper.make_node("MatMul", ["enc.weight", "audio_signal"], ["projected"]),
        helper.make_node(
            "Slice", ["projected", "starts", "ends", "axes", "steps"], ["outputs"]
        ),
        helper.make_node("Add", ["length", "one"], ["length_up"]),
        helper.make_node("Div", ["length_up", "two"], ["encoded_lengths"]),
    ]
    graph = helper.make_graph(
        nodes,
        "tiny-encoder",
        [
            helper.make_tensor_value_info(
                "audio_signal", TensorProto.FLOAT, [1, MEL_BINS, "frames"]
            ),
            helper.make_tensor_value_info("length", TensorProto.INT64, [1]),
        ],
        [
            helper.make_tensor_value_info("outputs", TensorProto.FLOAT, [1, WIDTH, "encoded"]),
            helper.make_tensor_value_info("encoded_lengths", TensorProto.INT64, [1]),
        ],
        initializer=[
            table("enc.weight", 0, WIDTH, MEL_BINS),
            shape("starts", [0]),
            shape("ends", [2**31 - 1]),
            shape("axes", [2]),
            shape("steps", [STRIDE]),
            helper.make_tensor("one", TensorProto.INT64, [1], [1]),
            helper.make_tensor("two", TensorProto.INT64, [1], [2]),
        ],
    )
    save(graph, "tiny-encoder.onnx")


def decoder() -> None:
    """Writes the decoder and joint: logits from the frame, the last token
    and both states; the next first state from the last token."""
    nodes = [
        helper.make_node("Reshape", ["encoder_outputs", "frame_shape"], ["frame"]),
        helper.make_node("MatMul", ["frame", "joint.frame"], ["from_frame"]),
        helper.make_node("Reshape", ["targets", "token_shape"], ["token"]),
        helper.make_node("Gather", ["joint.token", "token"], ["from_token"], axis=0),
        helper.make_node("Reshape", ["input_states_1", "state_flat"], ["first"]),
        helper.make_node("MatMul", ["first", "joint.first"], ["from_first"]),
        helper.make_node("Reshape", ["input_states_2", "state_flat"], ["second"]),
        helper.make_node("MatMul", ["second", "joint.second"], ["from_second"]),
        helper.make_node("Add", ["from_frame", "from_token"], ["sum_1"]),
        helper.make_node("Add", ["sum_1", "from_first"], ["sum_2"]),
        helper.make_node("Add", ["sum_2", "from_second"], ["sum_3"]),
        helper.make_node("Reshape", ["sum_3", "logits_shape"], ["outputs"]),
        helper.make_node("Mul", ["input_states_1", "half"], ["halved"]),
        helper.make_node("Gather", ["state.token", "token"], ["push"], axis=0),
        helper.make_node("Reshape", ["push", "state_shape"], ["push_3d"]),
        helper.make_node("Add", ["halved", "push_3d"], ["output_states_1"]),
        helper.make_node("Add", ["input_states_2", "quarter"], ["output_states_2"]),
        helper.make_node("Identity", ["target_length"], ["prednet_lengths"]),
    ]
    state = [1, 1, STATE]
    graph = helper.make_graph(
        nodes,
        "tiny-decoder",
        [
            helper.make_tensor_value_info("encoder_outputs", TensorProto.FLOAT, [1, WIDTH, 1]),
            helper.make_tensor_value_info("targets", TensorProto.INT32, [1, 1]),
            helper.make_tensor_value_info("target_length", TensorProto.INT32, [1]),
            helper.make_tensor_value_info("input_states_1", TensorProto.FLOAT, state),
            helper.make_tensor_value_info("input_states_2", TensorProto.FLOAT, state),
        ],
        [
            helper.make_tensor_value_info("outputs", TensorProto.FLOAT, [1, 1, 1, LOGITS]),
            helper.make_tensor_value_info("prednet_lengths", TensorProto.INT32, [1]),
            helper.make_tensor_value_info("output_states_1", TensorProto.FLOAT, state),
            helper.make_tensor_value_info("output_states_2", TensorProto.FLOAT, state),
        ],
        initializer=[
            table("joint.frame", 1, WIDTH, LOGITS),
            table("joint.token", 2, PIECES + 1, LOGITS),
            table("joint.first", 3, STATE, LOGITS),
            table("joint.second", 4, STATE, LOGITS),
            table("state.token", 5, PIECES + 1, STATE),
            shape("frame_shape", [1, WIDTH]),
            shape("token_shape", [1]),
            shape("state_flat", [1, STATE]),
            shape("state_shape", state),
            shape("logits_shape", [1, 1, 1, LOGITS]),
            helper.make_tensor("half", TensorProto.FLOAT, [], [0.5]),
            helper.make_tensor("quarter", TensorProto.FLOAT, [], [0.25]),
        ],
    )
    save(graph, "tiny-decoder.onnx")


if __name__ == "__main__":
    encoder()
    decoder()
