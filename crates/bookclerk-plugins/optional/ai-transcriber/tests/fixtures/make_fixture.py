"""Rebuilds the transcriber plugin's test graphs.

`tiny-encoder.onnx` and `tiny-decoder.onnx` have the inputs and outputs of
a published Parakeet TDT export, at toy sizes: 4 mel bands, encoder frames
of 3 numbers, one encoder frame per 2 feature frames, 5 vocabulary pieces
and a blank, 3 durations and one layer of decoder state 2 numbers wide.

Every weight is a formula of its indexes (see `weight` below), and
`tests/support/tiny_model.rs` holds the same formulas, so a test can work
out what the graphs must give without running any of the plugin's code.

`tiny-whisper-encoder.onnx`, `tiny-whisper-decoder.onnx` and
`tiny-whisper-decoder-with-past.onnx` have the inputs and outputs of a
Whisper export with the attention output the pack builder adds, at toy
sizes: 2 mel bands, encoder frames of 2 numbers, one decoder layer, 16
tokens and 2 alignment heads. What they give follows a few rules a test
can restate (`tests/support/tiny_whisper.rs`):

- The encoder gives every second feature frame.
- The logits after reading a token are a row of `NEXT` for the token, plus
  `END_LOGIT` for the end mark from position `END_POSITION` on, plus the
  mean difference of the two bands, times `LANGUAGE_LOGIT`, for the first
  language token and its negative for the second.
- The decoder's own key and value are the tokens read so far, so the
  later-step graph knows its position from their length.
- Both heads listen to `STEP` frames from frame `STEP * (position - 3)`.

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


WHISPER_MEL_BINS = 2
WHISPER_FRAMES = 3000
WHISPER_ENCODED = 1500
WHISPER_TOKENS = 16
#: The first and second language token.
WHISPER_LANGUAGES = (10, 11)
#: The end mark.
WHISPER_END = 8
#: Position from which the end mark wins.
END_POSITION = 8
END_LOGIT = 20.0
LANGUAGE_LOGIT = 100.0
#: Positions the decoder tells apart; later ones count as the last.
POSITIONS = 16
#: Frames a position listens to, and how far the next one starts after it.
STEP = 25
#: `(token read, token that follows, logit)`: after the prompt's last token
#: (14) comes " a" (3), or "ab" (6) when that may not be written first.
NEXT = [(14, 3, 5.0), (14, 6, 4.0), (3, 4, 5.0), (4, 5, 5.0), (5, 2, 5.0), (2, 3, 5.0), (6, 2, 5.0)]


def floats(name: str, dims: list[int], values: list[float]) -> onnx.TensorProto:
    """Floats as a graph constant."""
    return helper.make_tensor(name, TensorProto.FLOAT, dims, values)


def whisper_constants() -> list[onnx.TensorProto]:
    """The constants both decoder graphs share."""
    follows = [0.0] * (WHISPER_TOKENS * WHISPER_TOKENS)
    for read, written, logit in NEXT:
        follows[read * WHISPER_TOKENS + written] = logit
    by_position = [0.0] * (POSITIONS * WHISPER_TOKENS)
    for position in range(END_POSITION, POSITIONS):
        by_position[position * WHISPER_TOKENS + WHISPER_END] = END_LOGIT
    by_audio = [0.0] * WHISPER_TOKENS
    by_audio[WHISPER_LANGUAGES[0]] = LANGUAGE_LOGIT
    by_audio[WHISPER_LANGUAGES[1]] = -LANGUAGE_LOGIT
    return [
        floats("follows", [WHISPER_TOKENS, WHISPER_TOKENS], follows),
        floats("by_position", [POSITIONS, WHISPER_TOKENS], by_position),
        floats("by_audio", [WHISPER_TOKENS], by_audio),
        floats("bands", [WHISPER_MEL_BINS, 1], [1.0, -1.0]),
        floats("half", [], [0.5]),
        shape("flat", [-1]),
        shape("column", [-1, 1]),
        shape("own_shape", [1, 1, -1, 1]),
        shape("attention_shape", [1, 1, -1, WHISPER_ENCODED]),
        shape("states_shape", [1, WHISPER_ENCODED, WHISPER_MEL_BINS]),
        shape("cross_shape", [1, 1, WHISPER_ENCODED, WHISPER_MEL_BINS]),
        helper.make_tensor("last_position", TensorProto.INT64, [], [POSITIONS - 1]),
        helper.make_tensor("zero", TensorProto.INT64, [], [0]),
        helper.make_tensor("one", TensorProto.INT64, [], [1]),
        helper.make_tensor("prompt_rows", TensorProto.INT64, [], [3]),
        helper.make_tensor("step", TensorProto.INT64, [], [STEP]),
        helper.make_tensor("frame_count", TensorProto.INT64, [], [WHISPER_ENCODED]),
    ]


def whisper_logits_and_attention() -> list[onnx.NodeProto]:
    """Nodes from `ids` (`[n]`), `positions` (`[n]`) and `states`
    (`[1, 1500, 2]`) to `logits` and `alignment_attention`."""
    return [
        helper.make_node("Gather", ["follows", "ids"], ["from_token"], axis=0),
        helper.make_node("Min", ["positions", "last_position"], ["known_positions"]),
        helper.make_node("Gather", ["by_position", "known_positions"], ["from_position"], axis=0),
        helper.make_node("MatMul", ["states", "bands"], ["difference"]),
        helper.make_node("ReduceMean", ["difference"], ["mean"], keepdims=1),
        helper.make_node("Mul", ["mean", "by_audio"], ["from_audio"]),
        helper.make_node("Add", ["from_token", "from_position"], ["sum"]),
        helper.make_node("Add", ["sum", "from_audio"], ["logits"]),
        helper.make_node("Sub", ["positions", "prompt_rows"], ["written"]),
        helper.make_node("Max", ["written", "zero"], ["written_up"]),
        helper.make_node("Mul", ["written_up", "step"], ["from_frame"]),
        helper.make_node("Add", ["from_frame", "step"], ["to_frame"]),
        helper.make_node("Reshape", ["from_frame", "column"], ["from_column"]),
        helper.make_node("Reshape", ["to_frame", "column"], ["to_column"]),
        helper.make_node("Range", ["zero", "frame_count", "one"], ["frame_numbers"]),
        helper.make_node("GreaterOrEqual", ["frame_numbers", "from_column"], ["after"]),
        helper.make_node("Less", ["frame_numbers", "to_column"], ["before"]),
        helper.make_node("And", ["after", "before"], ["heard"]),
        helper.make_node("Cast", ["heard"], ["heard_float"], to=TensorProto.FLOAT),
        helper.make_node("Reshape", ["heard_float", "attention_shape"], ["head_0"]),
        helper.make_node("Mul", ["head_0", "half"], ["head_1"]),
        helper.make_node("Concat", ["head_0", "head_1"], ["alignment_attention"], axis=1),
    ]


def whisper_outputs(rows: str | int) -> list[onnx.ValueInfoProto]:
    """The outputs both decoder graphs share."""
    own = [1, 1, "length", 1]
    return [
        helper.make_tensor_value_info("logits", TensorProto.FLOAT, [1, rows, WHISPER_TOKENS]),
        helper.make_tensor_value_info("present.0.decoder.key", TensorProto.FLOAT, own),
        helper.make_tensor_value_info("present.0.decoder.value", TensorProto.FLOAT, own),
        helper.make_tensor_value_info("alignment_attention", TensorProto.FLOAT, [1, 2, rows, WHISPER_ENCODED]),
    ]


def whisper_encoder() -> None:
    """Writes the Whisper encoder: every second feature frame."""
    nodes = [
        helper.make_node("Slice", ["input_features", "starts", "ends", "axes", "steps"], ["thinned"]),
        helper.make_node("Transpose", ["thinned"], ["last_hidden_state"], perm=[0, 2, 1]),
    ]
    graph = helper.make_graph(
        nodes,
        "tiny-whisper-encoder",
        [helper.make_tensor_value_info("input_features", TensorProto.FLOAT, [1, WHISPER_MEL_BINS, WHISPER_FRAMES])],
        [helper.make_tensor_value_info("last_hidden_state", TensorProto.FLOAT, [1, WHISPER_ENCODED, WHISPER_MEL_BINS])],
        initializer=[shape("starts", [0]), shape("ends", [2**31 - 1]), shape("axes", [2]), shape("steps", [2])],
    )
    save(graph, "tiny-whisper-encoder.onnx")


def whisper_decoder() -> None:
    """Writes the first-step decoder: reads a whole prompt."""
    cross = [1, 1, WHISPER_ENCODED, WHISPER_MEL_BINS]
    nodes = [
        helper.make_node("Reshape", ["input_ids", "flat"], ["ids"]),
        helper.make_node("Shape", ["ids"], ["count_shape"]),
        helper.make_node("Squeeze", ["count_shape"], ["count"]),
        helper.make_node("Range", ["zero", "count", "one"], ["positions"]),
        helper.make_node("Identity", ["encoder_hidden_states"], ["states"]),
        *whisper_logits_and_attention(),
        helper.make_node("Cast", ["ids"], ["ids_float"], to=TensorProto.FLOAT),
        helper.make_node("Reshape", ["ids_float", "own_shape"], ["present.0.decoder.key"]),
        helper.make_node("Identity", ["present.0.decoder.key"], ["present.0.decoder.value"]),
        helper.make_node("Reshape", ["encoder_hidden_states", "cross_shape"], ["present.0.encoder.key"]),
        helper.make_node("Identity", ["present.0.encoder.key"], ["present.0.encoder.value"]),
    ]
    graph = helper.make_graph(
        nodes,
        "tiny-whisper-decoder",
        [
            helper.make_tensor_value_info("input_ids", TensorProto.INT64, [1, "tokens"]),
            helper.make_tensor_value_info("encoder_hidden_states", TensorProto.FLOAT, [1, WHISPER_ENCODED, WHISPER_MEL_BINS]),
        ],
        [
            *whisper_outputs("tokens"),
            helper.make_tensor_value_info("present.0.encoder.key", TensorProto.FLOAT, cross),
            helper.make_tensor_value_info("present.0.encoder.value", TensorProto.FLOAT, cross),
        ],
        initializer=whisper_constants(),
    )
    save(graph, "tiny-whisper-decoder.onnx")


def whisper_decoder_with_past() -> None:
    """Writes the later-step decoder: reads one token after the tokens its
    own key lists."""
    own = [1, 1, "past", 1]
    cross = [1, 1, WHISPER_ENCODED, WHISPER_MEL_BINS]
    nodes = [
        helper.make_node("Reshape", ["input_ids", "flat"], ["ids"]),
        helper.make_node("Reshape", ["past_key_values.0.decoder.key", "flat"], ["read"]),
        helper.make_node("Shape", ["read"], ["positions"]),
        helper.make_node("Reshape", ["past_key_values.0.encoder.key", "states_shape"], ["states"]),
        *whisper_logits_and_attention(),
        helper.make_node("Cast", ["ids"], ["ids_float"], to=TensorProto.FLOAT),
        helper.make_node("Reshape", ["ids_float", "own_shape"], ["new"]),
        helper.make_node("Concat", ["past_key_values.0.decoder.key", "new"], ["present.0.decoder.key"], axis=2),
        helper.make_node("Concat", ["past_key_values.0.decoder.value", "new"], ["present.0.decoder.value"], axis=2),
    ]
    graph = helper.make_graph(
        nodes,
        "tiny-whisper-decoder-with-past",
        [
            helper.make_tensor_value_info("input_ids", TensorProto.INT64, [1, 1]),
            helper.make_tensor_value_info("past_key_values.0.decoder.key", TensorProto.FLOAT, own),
            helper.make_tensor_value_info("past_key_values.0.decoder.value", TensorProto.FLOAT, own),
            helper.make_tensor_value_info("past_key_values.0.encoder.key", TensorProto.FLOAT, cross),
            helper.make_tensor_value_info("past_key_values.0.encoder.value", TensorProto.FLOAT, cross),
        ],
        whisper_outputs(1),
        initializer=whisper_constants(),
    )
    save(graph, "tiny-whisper-decoder-with-past.onnx")


if __name__ == "__main__":
    encoder()
    decoder()
    whisper_encoder()
    whisper_decoder()
    whisper_decoder_with_past()
