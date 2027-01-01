"""GENERATED FILE - do not edit. Run `python3 scripts/gen-plugin-abi.py --write` after changing crates/bookclerk-plugin-abi/schema/plugin.capnp.

Unpacked single-segment Cap'n Proto codecs for every struct and method
envelope in ``plugin.capnp``. Layout numbers come from
``schema/plugin.layout.json`` (Cap'n Proto compiler output), not from
hand-derived tables. Pointer targets are allocated in declaration order,
depth first, matching the ``capnpc-rust`` builder so Rust, TypeScript, and
Python produce byte-identical messages for the same value.
"""

from __future__ import annotations

from typing import Any

from . import _abi as A
from ._capnp import (
    _CapnpMessage,
    _CapnpReader,
    _CapnpStruct,
    _CapTable,
    _StructReader,
    NO_CAPS,
)


class _Codec:
    """Struct codec over the runtime Cap'n builders/readers."""

    def __init__(self, data_words: int, pointer_count: int, write: Any, read: Any) -> None:
        self.data_words = data_words
        self.pointer_count = pointer_count
        self.write = write
        self.read = read


def _encode_message(codec: _Codec, value: Any, caps: _CapTable = NO_CAPS) -> bytes:
    """Encode ``value`` as a standalone unpacked Cap'n message."""
    msg = _CapnpMessage()
    codec.write(msg.init_root(codec.data_words, codec.pointer_count), value, caps)
    return msg.finish()


def _decode_message(codec: _Codec, data: bytes, caps: _CapTable = NO_CAPS) -> Any:
    """Decode a standalone unpacked Cap'n message."""
    return codec.read(_CapnpReader(data).root(codec.data_words, codec.pointer_count), caps)


def _ord(table: tuple[str, ...], name: str, enum_name: str) -> int:
    try:
        return table.index(name)
    except ValueError as exc:
        raise ValueError(f"unknown {enum_name} value: {name}") from exc


def _from_ord(table: tuple[str, ...], ordinal: int, enum_name: str) -> str:
    if ordinal < 0 or ordinal >= len(table):
        raise ValueError(f"unknown {enum_name} ordinal: {ordinal}")
    return table[ordinal]


def _from_ord_or(table: tuple[str, ...], ordinal: int, fallback: str) -> str:
    """Reads an open enum: an ordinal newer than this SDK reads as `fallback`."""
    return table[ordinal] if 0 <= ordinal < len(table) else fallback


def _write_scalar_limits(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["maxScalarBytes"])
    s.set_u32(1, v["maxStreamWindowBytes"])
    s.set_u32(2, v["maxListPage"])


def _read_scalar_limits(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "maxScalarBytes": s.get_u32(0),
        "maxStreamWindowBytes": s.get_u32(1),
        "maxListPage": s.get_u32(2),
    }


_scalar_limits_codec = _Codec(2, 0, _write_scalar_limits, _read_scalar_limits)
"""Wire codec for ``ScalarLimits`` (2 data words, 0 pointers)."""


def _write_plugin_error(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["code"])
    s.set_text(1, v["message"])
    s.set_text(2, v["details"])


def _read_plugin_error(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "code": s.get_text(0),
        "message": s.get_text(1),
        "details": s.get_text(2),
    }


_plugin_error_codec = _Codec(0, 3, _write_plugin_error, _read_plugin_error)
"""Wire codec for ``PluginError`` (0 data words, 3 pointers)."""


def _write_object_metadata(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_u64(0, v["size"])
    s.set_text(1, v["contentType"])
    s.set_text(2, v["etag"])
    s.set_data(3, v["sha256"])
    s.set_u64(1, v["modifiedAtMs"])
    s.set_text(4, v["versionId"])
    s.set_text(5, v["signature"])


def _read_object_metadata(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "size": s.get_u64(0),
        "contentType": s.get_text(1),
        "etag": s.get_text(2),
        "sha256": s.get_data(3),
        "modifiedAtMs": s.get_u64(1),
        "versionId": s.get_text(4),
        "signature": s.get_text(5),
    }


_object_metadata_codec = _Codec(2, 6, _write_object_metadata, _read_object_metadata)
"""Wire codec for ``ObjectMetadata`` (2 data words, 6 pointers)."""


def _write_object_info(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_u64(0, v["size"])
    s.set_text(1, v["etag"])
    s.set_u64(1, v["modifiedAtMs"])
    s.set_text(2, v["versionId"])
    s.set_text(3, v["signature"])


def _read_object_info(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "size": s.get_u64(0),
        "etag": s.get_text(1),
        "modifiedAtMs": s.get_u64(1),
        "versionId": s.get_text(2),
        "signature": s.get_text(3),
    }


_object_info_codec = _Codec(2, 4, _write_object_info, _read_object_info)
"""Wire codec for ``ObjectInfo`` (2 data words, 4 pointers)."""


def _write_list_options(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["prefix"])
    s.set_text(1, v["cursor"])
    s.set_u32(0, v["limit"])
    s.set_bool(32, v["withSignatures"])
    s.set_u64(1, v["modifiedSinceMs"])


def _read_list_options(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "prefix": s.get_text(0),
        "cursor": s.get_text(1),
        "limit": s.get_u32(0),
        "withSignatures": s.get_bool(32),
        "modifiedSinceMs": s.get_u64(1),
    }


_list_options_codec = _Codec(2, 2, _write_list_options, _read_list_options)
"""Wire codec for ``ListOptions`` (2 data words, 2 pointers)."""


def _write_list_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["objects"]), 2, 4)
    for item, elem in zip(items, v["objects"], strict=True):
        _object_info_codec.write(item, elem, caps)
    s.set_text(1, v["nextCursor"])
    s.set_bool(0, v["signaturesIncluded"])
    s.set_bool(1, v["modifiedSinceApplied"])


def _read_list_page(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "objects": [_object_info_codec.read(item, caps) for item in s.get_struct_list(0, 2, 4)],
        "nextCursor": s.get_text(1),
        "signaturesIncluded": s.get_bool(0),
        "modifiedSinceApplied": s.get_bool(1),
    }


_list_page_codec = _Codec(1, 2, _write_list_page, _read_list_page)
"""Wire codec for ``ListPage`` (1 data words, 2 pointers)."""


def _write_byte_range(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u64(0, v["offset"])
    s.set_u64(1, v["length"])


def _read_byte_range(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "offset": s.get_u64(0),
        "length": s.get_u64(1),
    }


_byte_range_codec = _Codec(2, 0, _write_byte_range, _read_byte_range)
"""Wire codec for ``ByteRange`` (2 data words, 0 pointers)."""


def _write_read_options(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("range") is not None:
        _byte_range_codec.write(s.init_struct(0, 2, 0), v["range"], caps)


def _read_read_options(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "range": _byte_range_codec.read(s.get_struct(0, 2, 0), caps),
    }


_read_options_codec = _Codec(0, 1, _write_read_options, _read_read_options)
"""Wire codec for ``ReadOptions`` (0 data words, 1 pointers)."""


def _write_write_options(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["contentType"])
    s.set_u64(0, v["contentLength"])
    s.set_data(1, v["sha256"])
    s.set_text(2, v["commitToken"])
    s.set_bool(64, v["stageOnly"])
    s.set_text(3, v["ifMatch"])
    s.set_bool(65, v["ifNoneMatch"])


def _read_write_options(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "contentType": s.get_text(0),
        "contentLength": s.get_u64(0),
        "sha256": s.get_data(1),
        "commitToken": s.get_text(2),
        "stageOnly": s.get_bool(64),
        "ifMatch": s.get_text(3),
        "ifNoneMatch": s.get_bool(65),
    }


_write_options_codec = _Codec(2, 4, _write_write_options, _read_write_options)
"""Wire codec for ``WriteOptions`` (2 data words, 4 pointers)."""


def _write_put_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_u64(0, v["bytesWritten"])
    s.set_text(1, v["etag"])
    s.set_data(2, v["sha256"])
    s.set_u64(1, v["modifiedAtMs"])
    s.set_text(3, v["versionId"])
    s.set_text(4, v["signature"])
    s.set_bool(128, v["conditionCheckedFirst"])


def _read_put_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "bytesWritten": s.get_u64(0),
        "etag": s.get_text(1),
        "sha256": s.get_data(2),
        "modifiedAtMs": s.get_u64(1),
        "versionId": s.get_text(3),
        "signature": s.get_text(4),
        "conditionCheckedFirst": s.get_bool(128),
    }


_put_result_codec = _Codec(3, 5, _write_put_result, _read_put_result)
"""Wire codec for ``PutResult`` (3 data words, 5 pointers)."""


def _write_copy_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u64(0, v["bytesCopied"])


def _read_copy_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "bytesCopied": s.get_u64(0),
    }


_copy_result_codec = _Codec(1, 0, _write_copy_result, _read_copy_result)
"""Wire codec for ``CopyResult`` (1 data words, 0 pointers)."""


def _write_move_options(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["noOverwrite"])
    s.set_text(0, v["ifSourceMatch"])


def _read_move_options(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "noOverwrite": s.get_bool(0),
        "ifSourceMatch": s.get_text(0),
    }


_move_options_codec = _Codec(1, 1, _write_move_options, _read_move_options)
"""Wire codec for ``MoveOptions`` (1 data words, 1 pointers)."""


def _write_move_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["atomic"])
    s.set_bool(1, v["alreadyMoved"])


def _read_move_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "atomic": s.get_bool(0),
        "alreadyMoved": s.get_bool(1),
    }


_move_result_codec = _Codec(1, 0, _write_move_result, _read_move_result)
"""Wire codec for ``MoveResult`` (1 data words, 0 pointers)."""


def _write_key_pair(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["from"])
    s.set_text(1, v["to"])


def _read_key_pair(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "from": s.get_text(0),
        "to": s.get_text(1),
    }


_key_pair_codec = _Codec(0, 2, _write_key_pair, _read_key_pair)
"""Wire codec for ``KeyPair`` (0 data words, 2 pointers)."""


def _write_move_many_target(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "pairs":
        s.set_u16(0, 0)
        items = s.init_struct_list(0, len(v["value"]), 0, 2)
        for item, elem in zip(items, v["value"], strict=True):
            _key_pair_codec.write(item, elem, caps)
    elif kind == "prefix":
        s.set_u16(0, 1)
        _key_pair_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    else:
        raise ValueError(f"unknown MoveManyTarget union member: {kind}")


def _read_move_many_target(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "pairs", "value": [_key_pair_codec.read(item, caps) for item in s.get_struct_list(0, 0, 2)]}
    elif disc == 1:
        return {"kind": "prefix", "value": _key_pair_codec.read(s.get_struct(0, 0, 2), caps)}
    raise ValueError(f"unknown MoveManyTarget union member: {disc}")


_move_many_target_codec = _Codec(1, 1, _write_move_many_target, _read_move_many_target)
"""Wire codec for ``MoveManyTarget`` (1 data words, 1 pointers)."""


def _write_move_many_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("target") is not None:
        _move_many_target_codec.write(s.init_struct(0, 1, 1), v["target"], caps)
    s.set_text(1, v["cursor"])
    s.set_u32(0, v["limit"])
    if v.get("options") is not None:
        _move_options_codec.write(s.init_struct(2, 1, 1), v["options"], caps)


def _read_move_many_request(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "target": _move_many_target_codec.read(s.get_struct(0, 1, 1), caps),
        "cursor": s.get_text(1),
        "limit": s.get_u32(0),
        "options": _move_options_codec.read(s.get_struct(2, 1, 1), caps),
    }


_move_many_request_codec = _Codec(1, 3, _write_move_many_request, _read_move_many_request)
"""Wire codec for ``MoveManyRequest`` (1 data words, 3 pointers)."""


def _write_key_outcome(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    if v.get("error") is not None:
        _plugin_error_codec.write(s.init_struct(1, 0, 3), v["error"], caps)


def _read_key_outcome(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "error": _plugin_error_codec.read(s.get_struct(1, 0, 3), caps),
    }


_key_outcome_codec = _Codec(0, 2, _write_key_outcome, _read_key_outcome)
"""Wire codec for ``KeyOutcome`` (0 data words, 2 pointers)."""


def _write_move_many_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["results"]), 0, 2)
    for item, elem in zip(items, v["results"], strict=True):
        _key_outcome_codec.write(item, elem, caps)
    s.set_text(1, v["nextCursor"])
    s.set_bool(0, v["atomic"])
    s.set_u64(1, v["objectsMoved"])


def _read_move_many_page(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "results": [_key_outcome_codec.read(item, caps) for item in s.get_struct_list(0, 0, 2)],
        "nextCursor": s.get_text(1),
        "atomic": s.get_bool(0),
        "objectsMoved": s.get_u64(1),
    }


_move_many_page_codec = _Codec(2, 2, _write_move_many_page, _read_move_many_page)
"""Wire codec for ``MoveManyPage`` (2 data words, 2 pointers)."""


def _write_delete_many_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["results"]), 0, 2)
    for item, elem in zip(items, v["results"], strict=True):
        _key_outcome_codec.write(item, elem, caps)


def _read_delete_many_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "results": [_key_outcome_codec.read(item, caps) for item in s.get_struct_list(0, 0, 2)],
    }


_delete_many_result_codec = _Codec(0, 1, _write_delete_many_result, _read_delete_many_result)
"""Wire codec for ``DeleteManyResult`` (0 data words, 1 pointers)."""


def _write_head_many_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["objects"]), 1, 1)
    for item, elem in zip(items, v["objects"], strict=True):
        _head_ok_codec.write(item, elem, caps)


def _read_head_many_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "objects": [_head_ok_codec.read(item, caps) for item in s.get_struct_list(0, 1, 1)],
    }


_head_many_result_codec = _Codec(0, 1, _write_head_many_result, _read_head_many_result)
"""Wire codec for ``HeadManyResult`` (0 data words, 1 pointers)."""


def _write_translate_keys_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["keys"])


def _read_translate_keys_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "keys": s.get_text_list(0),
    }


_translate_keys_result_codec = _Codec(0, 1, _write_translate_keys_result, _read_translate_keys_result)
"""Wire codec for ``TranslateKeysResult`` (0 data words, 1 pointers)."""


def _write_changes_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["cursor"])
    s.set_u32(0, v["limit"])


def _read_changes_request(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "cursor": s.get_text(0),
        "limit": s.get_u32(0),
    }


_changes_request_codec = _Codec(1, 1, _write_changes_request, _read_changes_request)
"""Wire codec for ``ChangesRequest`` (1 data words, 1 pointers)."""


def _write_object_change(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_u16(0, _ord(A.OBJECT_CHANGE_KINDS, v["kind"], "ObjectChangeKind"))
    if v.get("info") is not None:
        _object_info_codec.write(s.init_struct(1, 2, 4), v["info"], caps)


def _read_object_change(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "kind": _from_ord_or(A.OBJECT_CHANGE_KINDS, s.get_u16(0), "changed"),
        "info": _object_info_codec.read(s.get_struct(1, 2, 4), caps),
    }


_object_change_codec = _Codec(1, 2, _write_object_change, _read_object_change)
"""Wire codec for ``ObjectChange`` (1 data words, 2 pointers)."""


def _write_changes_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["changes"]), 1, 2)
    for item, elem in zip(items, v["changes"], strict=True):
        _object_change_codec.write(item, elem, caps)
    s.set_text(1, v["cursor"])
    s.set_bool(0, v["more"])
    s.set_bool(1, v["complete"])
    s.set_bool(2, v["liveWatch"])
    s.set_bool(3, v["feedOff"])


def _read_changes_page(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "changes": [_object_change_codec.read(item, caps) for item in s.get_struct_list(0, 1, 2)],
        "cursor": s.get_text(1),
        "more": s.get_bool(0),
        "complete": s.get_bool(1),
        "liveWatch": s.get_bool(2),
        "feedOff": s.get_bool(3),
    }


_changes_page_codec = _Codec(1, 2, _write_changes_page, _read_changes_page)
"""Wire codec for ``ChangesPage`` (1 data words, 2 pointers)."""


def _write_plugin_describe(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["apiVersion"])
    s.set_text(0, v["id"])
    s.set_text(1, v["displayName"])
    s.set_text_list(2, v["rpcFeatures"])
    if v.get("scalarLimits") is not None:
        _scalar_limits_codec.write(s.init_struct(3, 2, 0), v["scalarLimits"], caps)
    if v.get("capabilities") is not None:
        _plugin_capabilities_codec.write(s.init_struct(4, 1, 9), v["capabilities"], caps)
    s.set_u16(2, _ord(A.PORTAL_AUTH_MODES, v["portalAuthMode"], "PortalAuthMode"))
    if v.get("passwordEnvVar") is not None:
        s.set_text(5, v["passwordEnvVar"])
    s.set_text_list(6, v["aliases"])
    s.set_u32(2, v["sortKey"])
    if v.get("brand") is not None:
        _brand_codec.write(s.init_struct(7, 0, 6), v["brand"], caps)
    items = s.init_struct_list(8, len(v["configOptions"]), 0, 3)
    for item, elem in zip(items, v["configOptions"], strict=True):
        _config_option_codec.write(item, elem, caps)
    if v.get("cli") is not None:
        _cli_schema_codec.write(s.init_struct(9, 0, 1), v["cli"], caps)
    if v.get("catalog") is not None:
        _catalog_capabilities_codec.write(s.init_struct(10, 1, 3), v["catalog"], caps)
    if v.get("media") is not None:
        _media_support_codec.write(s.init_struct(11, 0, 3), v["media"], caps)


def _read_plugin_describe(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "apiVersion": s.get_u32(0),
        "id": s.get_text(0),
        "displayName": s.get_text(1),
        "rpcFeatures": s.get_text_list(2),
        "scalarLimits": _scalar_limits_codec.read(s.get_struct(3, 2, 0), caps),
        "capabilities": _plugin_capabilities_codec.read(s.get_struct(4, 1, 9), caps),
        "portalAuthMode": _from_ord(A.PORTAL_AUTH_MODES, s.get_u16(2), "PortalAuthMode"),
        "aliases": s.get_text_list(6),
        "sortKey": s.get_u32(2),
        "brand": _brand_codec.read(s.get_struct(7, 0, 6), caps),
        "configOptions": [_config_option_codec.read(item, caps) for item in s.get_struct_list(8, 0, 3)],
        "cli": _cli_schema_codec.read(s.get_struct(9, 0, 1), caps),
        "catalog": _catalog_capabilities_codec.read(s.get_struct(10, 1, 3), caps),
        "media": _media_support_codec.read(s.get_struct(11, 0, 3), caps),
    }
    password_env_var = s.get_text(5)
    if not (password_env_var == ""):
        out["passwordEnvVar"] = password_env_var
    return out


_plugin_describe_codec = _Codec(2, 12, _write_plugin_describe, _read_plugin_describe)
"""Wire codec for ``PluginDescribe`` (2 data words, 12 pointers)."""


def _write_oidc_client_template(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["clientId"])
    s.set_text(1, v["displayName"])
    s.set_text(2, v["callbackPath"])
    s.set_bool(0, v["publicClient"])
    s.set_text_list(3, v["defaultScopes"])
    s.set_bool(1, v["issueRefreshToken"])
    s.set_text(4, v["originConfigKey"])


def _read_oidc_client_template(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "clientId": s.get_text(0),
        "displayName": s.get_text(1),
        "callbackPath": s.get_text(2),
        "publicClient": s.get_bool(0),
        "defaultScopes": s.get_text_list(3),
        "issueRefreshToken": s.get_bool(1),
        "originConfigKey": s.get_text(4),
    }


_oidc_client_template_codec = _Codec(1, 5, _write_oidc_client_template, _read_oidc_client_template)
"""Wire codec for ``OidcClientTemplate`` (1 data words, 5 pointers)."""


def _write_oidc_clients_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["clients"]), 1, 5)
    for item, elem in zip(items, v["clients"], strict=True):
        _oidc_client_template_codec.write(item, elem, caps)


def _read_oidc_clients_ok(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "clients": [_oidc_client_template_codec.read(item, caps) for item in s.get_struct_list(0, 1, 5)],
    }


_oidc_clients_ok_codec = _Codec(0, 1, _write_oidc_clients_ok, _read_oidc_clients_ok)
"""Wire codec for ``OidcClientsOk`` (0 data words, 1 pointers)."""


def _write_oidc_clients_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _oidc_clients_ok_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown OidcClientsReply union member: {kind}")


def _read_oidc_clients_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _oidc_clients_ok_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown OidcClientsReply union member: {disc}")


_oidc_clients_reply_codec = _Codec(1, 1, _write_oidc_clients_reply, _read_oidc_clients_reply)
"""Wire codec for ``OidcClientsReply`` (1 data words, 1 pointers)."""


def _write_extensible_config(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["schemaVersion"])
    s.set_text(0, v["mediaType"])
    s.set_data(1, v["payload"])


def _read_extensible_config(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "schemaVersion": s.get_u32(0),
        "mediaType": s.get_text(0),
        "payload": s.get_data(1),
    }


_extensible_config_codec = _Codec(1, 2, _write_extensible_config, _read_extensible_config)
"""Wire codec for ``ExtensibleConfig`` (1 data words, 2 pointers)."""


def _write_bindings(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("config") is not None:
        _extensible_config_codec.write(s.init_struct(0, 1, 2), v["config"], caps)
    if v.get("secrets") is not None:
        _extensible_config_codec.write(s.init_struct(1, 1, 2), v["secrets"], caps)
    if v.get("adapter") is not None:
        _database_adapter_config_codec.write(s.init_struct(2, 1, 4), v["adapter"], caps)
    if v.get("events") is not None:
        if v["events"] is not None:
            s.set_cap(3, caps.export_cap(v["events"]))
    items = s.init_struct_list(4, len(v["databases"]), 0, 2)
    for item, elem in zip(items, v["databases"], strict=True):
        _named_database_codec.write(item, elem, caps)
    if v.get("cancel") is not None:
        if v["cancel"] is not None:
            s.set_cap(5, caps.export_cap(v["cancel"]))
    if v.get("storage") is not None:
        if v["storage"] is not None:
            s.set_cap(6, caps.export_cap(v["storage"]))
    items = s.init_struct_list(7, len(v["queues"]), 0, 3)
    for item, elem in zip(items, v["queues"], strict=True):
        _named_queue_codec.write(item, elem, caps)
    items = s.init_struct_list(8, len(v["kv"]), 0, 3)
    for item, elem in zip(items, v["kv"], strict=True):
        _named_kv_codec.write(item, elem, caps)
    if v.get("sockets") is not None:
        if v["sockets"] is not None:
            s.set_cap(9, caps.export_cap(v["sockets"]))
    if v.get("notify") is not None:
        if v["notify"] is not None:
            s.set_cap(10, caps.export_cap(v["notify"]))
    if v.get("network") is not None:
        _network_grant_codec.write(s.init_struct(11, 1, 3), v["network"], caps)
    if v.get("origin") is not None:
        if v["origin"] is not None:
            s.set_cap(12, caps.export_cap(v["origin"]))
    if v.get("ai") is not None:
        if v["ai"] is not None:
            s.set_cap(13, caps.export_cap(v["ai"]))
    if v.get("webhooks") is not None:
        if v["webhooks"] is not None:
            s.set_cap(14, caps.export_cap(v["webhooks"]))
    items = s.init_struct_list(15, len(v["hostEnv"]), 0, 2)
    for item, elem in zip(items, v["hostEnv"], strict=True):
        _host_value_codec.write(item, elem, caps)
    items = s.init_struct_list(16, len(v["hostFiles"]), 0, 2)
    for item, elem in zip(items, v["hostFiles"], strict=True):
        _host_value_codec.write(item, elem, caps)
    items = s.init_struct_list(17, len(v["buckets"]), 0, 2)
    for item, elem in zip(items, v["buckets"], strict=True):
        _named_bucket_codec.write(item, elem, caps)
    items = s.init_struct_list(18, len(v["metricsDatasets"]), 0, 2)
    for item, elem in zip(items, v["metricsDatasets"], strict=True):
        _named_metrics_dataset_codec.write(item, elem, caps)
    s.set_text_list(19, v["scopes"])
    if v.get("activity") is not None:
        if v["activity"] is not None:
            s.set_cap(20, caps.export_cap(v["activity"]))
    if v.get("patrons") is not None:
        if v["patrons"] is not None:
            s.set_cap(21, caps.export_cap(v["patrons"]))
    if v.get("library") is not None:
        if v["library"] is not None:
            s.set_cap(22, caps.export_cap(v["library"]))
    if v.get("discover") is not None:
        if v["discover"] is not None:
            s.set_cap(23, caps.export_cap(v["discover"]))


def _read_bindings(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "config": _extensible_config_codec.read(s.get_struct(0, 1, 2), caps),
        "secrets": _extensible_config_codec.read(s.get_struct(1, 1, 2), caps),
        "adapter": _database_adapter_config_codec.read(s.get_struct(2, 1, 4), caps),
        "databases": [_named_database_codec.read(item, caps) for item in s.get_struct_list(4, 0, 2)],
        "queues": [_named_queue_codec.read(item, caps) for item in s.get_struct_list(7, 0, 3)],
        "kv": [_named_kv_codec.read(item, caps) for item in s.get_struct_list(8, 0, 3)],
        "network": _network_grant_codec.read(s.get_struct(11, 1, 3), caps),
        "hostEnv": [_host_value_codec.read(item, caps) for item in s.get_struct_list(15, 0, 2)],
        "hostFiles": [_host_value_codec.read(item, caps) for item in s.get_struct_list(16, 0, 2)],
        "buckets": [_named_bucket_codec.read(item, caps) for item in s.get_struct_list(17, 0, 2)],
        "metricsDatasets": [_named_metrics_dataset_codec.read(item, caps) for item in s.get_struct_list(18, 0, 2)],
        "scopes": s.get_text_list(19),
    }
    events = caps.import_cap(s.get_cap_index(3))
    if not (events is None):
        out["events"] = events
    cancel = caps.import_cap(s.get_cap_index(5))
    if not (cancel is None):
        out["cancel"] = cancel
    storage = caps.import_cap(s.get_cap_index(6))
    if not (storage is None):
        out["storage"] = storage
    sockets = caps.import_cap(s.get_cap_index(9))
    if not (sockets is None):
        out["sockets"] = sockets
    notify = caps.import_cap(s.get_cap_index(10))
    if not (notify is None):
        out["notify"] = notify
    origin = caps.import_cap(s.get_cap_index(12))
    if not (origin is None):
        out["origin"] = origin
    ai = caps.import_cap(s.get_cap_index(13))
    if not (ai is None):
        out["ai"] = ai
    webhooks = caps.import_cap(s.get_cap_index(14))
    if not (webhooks is None):
        out["webhooks"] = webhooks
    activity = caps.import_cap(s.get_cap_index(20))
    if not (activity is None):
        out["activity"] = activity
    patrons = caps.import_cap(s.get_cap_index(21))
    if not (patrons is None):
        out["patrons"] = patrons
    library = caps.import_cap(s.get_cap_index(22))
    if not (library is None):
        out["library"] = library
    discover = caps.import_cap(s.get_cap_index(23))
    if not (discover is None):
        out["discover"] = discover
    return out


_bindings_codec = _Codec(0, 24, _write_bindings, _read_bindings)
"""Wire codec for ``Bindings`` (0 data words, 24 pointers)."""


def _write_host_value(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_text(1, v["value"])


def _read_host_value(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "value": s.get_text(1),
    }


_host_value_codec = _Codec(0, 2, _write_host_value, _read_host_value)
"""Wire codec for ``HostValue`` (0 data words, 2 pointers)."""


def _write_network_grant(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["outbound"])
    s.set_text_list(0, v["domains"])
    s.set_text_list(1, v["tcp"])
    items = s.init_struct_list(2, len(v["settings"]), 1, 3)
    for item, elem in zip(items, v["settings"], strict=True):
        _setting_network_grant_codec.write(item, elem, caps)


def _read_network_grant(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "outbound": s.get_bool(0),
        "domains": s.get_text_list(0),
        "tcp": s.get_text_list(1),
        "settings": [_setting_network_grant_codec.read(item, caps) for item in s.get_struct_list(2, 1, 3)],
    }


_network_grant_codec = _Codec(1, 3, _write_network_grant, _read_network_grant)
"""Wire codec for ``NetworkGrant`` (1 data words, 3 pointers)."""


def _write_setting_network_grant(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_u16(0, _ord(A.SETTING_NETWORK_KINDS, v["network"], "SettingNetworkKind"))
    if v.get("destination") is not None:
        s.set_text(1, v["destination"])
    s.set_u16(1, _ord(A.SETTING_GRANT_STATES, v["state"], "SettingGrantState"))
    if v.get("error") is not None:
        s.set_text(2, v["error"])


def _read_setting_network_grant(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "key": s.get_text(0),
        "network": _from_ord(A.SETTING_NETWORK_KINDS, s.get_u16(0), "SettingNetworkKind"),
        "state": _from_ord(A.SETTING_GRANT_STATES, s.get_u16(1), "SettingGrantState"),
    }
    destination = s.get_text(1)
    if not (destination == ""):
        out["destination"] = destination
    error = s.get_text(2)
    if not (error == ""):
        out["error"] = error
    return out


_setting_network_grant_codec = _Codec(1, 3, _write_setting_network_grant, _read_setting_network_grant)
"""Wire codec for ``SettingNetworkGrant`` (1 data words, 3 pointers)."""


def _write_entrypoints(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("eventConsumer") is not None:
        if v["eventConsumer"] is not None:
            s.set_cap(0, caps.export_cap(v["eventConsumer"]))
    if v.get("jobRunner") is not None:
        if v["jobRunner"] is not None:
            s.set_cap(1, caps.export_cap(v["jobRunner"]))
    if v.get("storefront") is not None:
        if v["storefront"] is not None:
            s.set_cap(2, caps.export_cap(v["storefront"]))
    if v.get("storage") is not None:
        if v["storage"] is not None:
            s.set_cap(3, caps.export_cap(v["storage"]))
    if v.get("databaseAdapter") is not None:
        if v["databaseAdapter"] is not None:
            s.set_cap(4, caps.export_cap(v["databaseAdapter"]))
    if v.get("remoteLibrary") is not None:
        if v["remoteLibrary"] is not None:
            s.set_cap(5, caps.export_cap(v["remoteLibrary"]))
    if v.get("cli") is not None:
        if v["cli"] is not None:
            s.set_cap(6, caps.export_cap(v["cli"]))
    if v.get("oidc") is not None:
        if v["oidc"] is not None:
            s.set_cap(7, caps.export_cap(v["oidc"]))
    if v.get("queueConsumer") is not None:
        if v["queueConsumer"] is not None:
            s.set_cap(8, caps.export_cap(v["queueConsumer"]))
    if v.get("scheduledHandler") is not None:
        if v["scheduledHandler"] is not None:
            s.set_cap(9, caps.export_cap(v["scheduledHandler"]))
    if v.get("metadata") is not None:
        if v["metadata"] is not None:
            s.set_cap(10, caps.export_cap(v["metadata"]))
    if v.get("mediaDownload") is not None:
        if v["mediaDownload"] is not None:
            s.set_cap(11, caps.export_cap(v["mediaDownload"]))
    if v.get("socketHandler") is not None:
        if v["socketHandler"] is not None:
            s.set_cap(12, caps.export_cap(v["socketHandler"]))
    if v.get("metadataFiles") is not None:
        if v["metadataFiles"] is not None:
            s.set_cap(13, caps.export_cap(v["metadataFiles"]))
    if v.get("notifier") is not None:
        if v["notifier"] is not None:
            s.set_cap(14, caps.export_cap(v["notifier"]))
    if v.get("ingress") is not None:
        if v["ingress"] is not None:
            s.set_cap(15, caps.export_cap(v["ingress"]))
    if v.get("ai") is not None:
        if v["ai"] is not None:
            s.set_cap(16, caps.export_cap(v["ai"]))
    if v.get("webhookHandler") is not None:
        if v["webhookHandler"] is not None:
            s.set_cap(17, caps.export_cap(v["webhookHandler"]))
    if v.get("provisioning") is not None:
        if v["provisioning"] is not None:
            s.set_cap(18, caps.export_cap(v["provisioning"]))
    if v.get("observabilityDestination") is not None:
        if v["observabilityDestination"] is not None:
            s.set_cap(19, caps.export_cap(v["observabilityDestination"]))


def _read_entrypoints(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    event_consumer = caps.import_cap(s.get_cap_index(0))
    if not (event_consumer is None):
        out["eventConsumer"] = event_consumer
    job_runner = caps.import_cap(s.get_cap_index(1))
    if not (job_runner is None):
        out["jobRunner"] = job_runner
    storefront = caps.import_cap(s.get_cap_index(2))
    if not (storefront is None):
        out["storefront"] = storefront
    storage = caps.import_cap(s.get_cap_index(3))
    if not (storage is None):
        out["storage"] = storage
    database_adapter = caps.import_cap(s.get_cap_index(4))
    if not (database_adapter is None):
        out["databaseAdapter"] = database_adapter
    remote_library = caps.import_cap(s.get_cap_index(5))
    if not (remote_library is None):
        out["remoteLibrary"] = remote_library
    cli = caps.import_cap(s.get_cap_index(6))
    if not (cli is None):
        out["cli"] = cli
    oidc = caps.import_cap(s.get_cap_index(7))
    if not (oidc is None):
        out["oidc"] = oidc
    queue_consumer = caps.import_cap(s.get_cap_index(8))
    if not (queue_consumer is None):
        out["queueConsumer"] = queue_consumer
    scheduled_handler = caps.import_cap(s.get_cap_index(9))
    if not (scheduled_handler is None):
        out["scheduledHandler"] = scheduled_handler
    metadata = caps.import_cap(s.get_cap_index(10))
    if not (metadata is None):
        out["metadata"] = metadata
    media_download = caps.import_cap(s.get_cap_index(11))
    if not (media_download is None):
        out["mediaDownload"] = media_download
    socket_handler = caps.import_cap(s.get_cap_index(12))
    if not (socket_handler is None):
        out["socketHandler"] = socket_handler
    metadata_files = caps.import_cap(s.get_cap_index(13))
    if not (metadata_files is None):
        out["metadataFiles"] = metadata_files
    notifier = caps.import_cap(s.get_cap_index(14))
    if not (notifier is None):
        out["notifier"] = notifier
    ingress = caps.import_cap(s.get_cap_index(15))
    if not (ingress is None):
        out["ingress"] = ingress
    ai = caps.import_cap(s.get_cap_index(16))
    if not (ai is None):
        out["ai"] = ai
    webhook_handler = caps.import_cap(s.get_cap_index(17))
    if not (webhook_handler is None):
        out["webhookHandler"] = webhook_handler
    provisioning = caps.import_cap(s.get_cap_index(18))
    if not (provisioning is None):
        out["provisioning"] = provisioning
    observability_destination = caps.import_cap(s.get_cap_index(19))
    if not (observability_destination is None):
        out["observabilityDestination"] = observability_destination
    return out


_entrypoints_codec = _Codec(0, 20, _write_entrypoints, _read_entrypoints)
"""Wire codec for ``Entrypoints`` (0 data words, 20 pointers)."""


def _write_entrypoints_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _entrypoints_codec.write(s.init_struct(0, 0, 20), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown EntrypointsReply union member: {kind}")


def _read_entrypoints_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _entrypoints_codec.read(s.get_struct(0, 0, 20), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown EntrypointsReply union member: {disc}")


_entrypoints_reply_codec = _Codec(1, 1, _write_entrypoints_reply, _read_entrypoints_reply)
"""Wire codec for ``EntrypointsReply`` (1 data words, 1 pointers)."""


def _write_job_invocation(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["payloadSchemaVersion"])
    s.set_text(0, v["invocationId"])
    s.set_text(1, v["commandType"])
    s.set_text(2, v["payloadJson"])
    s.set_text(3, v["idempotencyKey"])
    s.set_u32(1, v["attempt"])
    s.set_text(4, v["correlationId"])
    s.set_text(5, v["causationId"])
    s.set_u64(1, v["deadlineUnixMs"])
    s.set_text(6, v["checkpointJson"])
    s.set_u32(4, v["checkpointSchemaVersion"])
    s.set_u32(5, v["invocationSequence"])
    s.set_text(7, v["stepId"])


def _read_job_invocation(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "payloadSchemaVersion": s.get_u32(0),
        "invocationId": s.get_text(0),
        "commandType": s.get_text(1),
        "payloadJson": s.get_text(2),
        "idempotencyKey": s.get_text(3),
        "attempt": s.get_u32(1),
        "correlationId": s.get_text(4),
        "causationId": s.get_text(5),
        "deadlineUnixMs": s.get_u64(1),
        "checkpointJson": s.get_text(6),
        "checkpointSchemaVersion": s.get_u32(4),
        "invocationSequence": s.get_u32(5),
        "stepId": s.get_text(7),
    }


_job_invocation_codec = _Codec(3, 8, _write_job_invocation, _read_job_invocation)
"""Wire codec for ``JobInvocation`` (3 data words, 8 pointers)."""


def _write_completed_outcome(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["message"])
    s.set_u64(0, v["bytesCopied"])


def _read_completed_outcome(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "message": s.get_text(0),
        "bytesCopied": s.get_u64(0),
    }


_completed_outcome_codec = _Codec(1, 1, _write_completed_outcome, _read_completed_outcome)
"""Wire codec for ``CompletedOutcome`` (1 data words, 1 pointers)."""


def _write_retryable_outcome(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["message"])
    s.set_u64(0, v["retryAfterUnixMs"])


def _read_retryable_outcome(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "message": s.get_text(0),
        "retryAfterUnixMs": s.get_u64(0),
    }


_retryable_outcome_codec = _Codec(1, 1, _write_retryable_outcome, _read_retryable_outcome)
"""Wire codec for ``RetryableOutcome`` (1 data words, 1 pointers)."""


def _write_rejected_outcome(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["message"])


def _read_rejected_outcome(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "message": s.get_text(0),
    }


_rejected_outcome_codec = _Codec(0, 1, _write_rejected_outcome, _read_rejected_outcome)
"""Wire codec for ``RejectedOutcome`` (0 data words, 1 pointers)."""


def _write_cancelled_outcome(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["message"])


def _read_cancelled_outcome(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "message": s.get_text(0),
    }


_cancelled_outcome_codec = _Codec(0, 1, _write_cancelled_outcome, _read_cancelled_outcome)
"""Wire codec for ``CancelledOutcome`` (0 data words, 1 pointers)."""


def _write_suspended_outcome(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["checkpointJson"])
    s.set_u32(0, v["checkpointSchemaVersion"])
    s.set_u64(1, v["wakeAtUnixMs"])


def _read_suspended_outcome(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "checkpointJson": s.get_text(0),
        "checkpointSchemaVersion": s.get_u32(0),
        "wakeAtUnixMs": s.get_u64(1),
    }


_suspended_outcome_codec = _Codec(2, 1, _write_suspended_outcome, _read_suspended_outcome)
"""Wire codec for ``SuspendedOutcome`` (2 data words, 1 pointers)."""


def _write_job_outcome(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "completed":
        s.set_u16(0, 0)
        _completed_outcome_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "retryable":
        s.set_u16(0, 1)
        _retryable_outcome_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "rejected":
        s.set_u16(0, 2)
        _rejected_outcome_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "cancelled":
        s.set_u16(0, 3)
        _cancelled_outcome_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "suspended":
        s.set_u16(0, 4)
        _suspended_outcome_codec.write(s.init_struct(0, 2, 1), v["value"], caps)
    else:
        raise ValueError(f"unknown JobOutcome union member: {kind}")


def _read_job_outcome(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "completed", "value": _completed_outcome_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "retryable", "value": _retryable_outcome_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 2:
        return {"kind": "rejected", "value": _rejected_outcome_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 3:
        return {"kind": "cancelled", "value": _cancelled_outcome_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 4:
        return {"kind": "suspended", "value": _suspended_outcome_codec.read(s.get_struct(0, 2, 1), caps)}
    raise ValueError(f"unknown JobOutcome union member: {disc}")


_job_outcome_codec = _Codec(1, 1, _write_job_outcome, _read_job_outcome)
"""Wire codec for ``JobOutcome`` (1 data words, 1 pointers)."""


def _write_domain_event(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["eventId"])
    s.set_text(1, v["eventType"])
    s.set_u32(0, v["schemaVersion"])
    s.set_u64(1, v["occurredAtUnixMs"])
    s.set_text(2, v["accountId"])
    s.set_text(3, v["correlationId"])
    s.set_text(4, v["causationId"])
    s.set_text(5, v["deduplicationKey"])
    s.set_u32(1, v["deliveryAttempt"])
    s.set_data(6, v["payload"])
    s.set_text(7, v["checkpointJson"])
    s.set_u32(4, v["checkpointSchemaVersion"])
    s.set_u32(5, v["invocationSequence"])
    s.set_bool(192, v["resumePending"])
    s.set_text(8, v["source"])


def _read_domain_event(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "eventId": s.get_text(0),
        "eventType": s.get_text(1),
        "schemaVersion": s.get_u32(0),
        "occurredAtUnixMs": s.get_u64(1),
        "accountId": s.get_text(2),
        "correlationId": s.get_text(3),
        "causationId": s.get_text(4),
        "deduplicationKey": s.get_text(5),
        "deliveryAttempt": s.get_u32(1),
        "payload": s.get_data(6),
        "checkpointJson": s.get_text(7),
        "checkpointSchemaVersion": s.get_u32(4),
        "invocationSequence": s.get_u32(5),
        "resumePending": s.get_bool(192),
        "source": s.get_text(8),
    }


_domain_event_codec = _Codec(4, 9, _write_domain_event, _read_domain_event)
"""Wire codec for ``DomainEvent`` (4 data words, 9 pointers)."""


def _write_event_ack(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_event_ack(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "dummy": None,
    }


_event_ack_codec = _Codec(0, 0, _write_event_ack, _read_event_ack)
"""Wire codec for ``EventAck`` (0 data words, 0 pointers)."""


def _write_event_retry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u64(0, v["retryAtUnixMs"])
    s.set_text(0, v["reason"])


def _read_event_retry(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "retryAtUnixMs": s.get_u64(0),
        "reason": s.get_text(0),
    }


_event_retry_codec = _Codec(1, 1, _write_event_retry, _read_event_retry)
"""Wire codec for ``EventRetry`` (1 data words, 1 pointers)."""


def _write_event_reject(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["reason"])


def _read_event_reject(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "reason": s.get_text(0),
    }


_event_reject_codec = _Codec(0, 1, _write_event_reject, _read_event_reject)
"""Wire codec for ``EventReject`` (0 data words, 1 pointers)."""


def _write_event_dead_letter(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["reason"])


def _read_event_dead_letter(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "reason": s.get_text(0),
    }


_event_dead_letter_codec = _Codec(0, 1, _write_event_dead_letter, _read_event_dead_letter)
"""Wire codec for ``EventDeadLetter`` (0 data words, 1 pointers)."""


def _write_event_suspended(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["checkpointJson"])
    s.set_u32(0, v["checkpointSchemaVersion"])
    s.set_u64(1, v["wakeAtUnixMs"])
    s.set_text(1, v["wakeOnEventType"])
    s.set_text(2, v["wakeOnFilterJson"])


def _read_event_suspended(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "checkpointJson": s.get_text(0),
        "checkpointSchemaVersion": s.get_u32(0),
        "wakeAtUnixMs": s.get_u64(1),
        "wakeOnEventType": s.get_text(1),
        "wakeOnFilterJson": s.get_text(2),
    }


_event_suspended_codec = _Codec(2, 3, _write_event_suspended, _read_event_suspended)
"""Wire codec for ``EventSuspended`` (2 data words, 3 pointers)."""


def _write_event_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ack":
        s.set_u16(0, 0)
        _event_ack_codec.write(s.init_struct(0, 0, 0), v["value"], caps)
    elif kind == "retry":
        s.set_u16(0, 1)
        _event_retry_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "reject":
        s.set_u16(0, 2)
        _event_reject_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "deadLetter":
        s.set_u16(0, 3)
        _event_dead_letter_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "suspended":
        s.set_u16(0, 4)
        _event_suspended_codec.write(s.init_struct(0, 2, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown EventResult union member: {kind}")


def _read_event_result(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ack", "value": _event_ack_codec.read(s.get_struct(0, 0, 0), caps)}
    elif disc == 1:
        return {"kind": "retry", "value": _event_retry_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 2:
        return {"kind": "reject", "value": _event_reject_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 3:
        return {"kind": "deadLetter", "value": _event_dead_letter_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 4:
        return {"kind": "suspended", "value": _event_suspended_codec.read(s.get_struct(0, 2, 3), caps)}
    raise ValueError(f"unknown EventResult union member: {disc}")


_event_result_codec = _Codec(1, 1, _write_event_result, _read_event_result)
"""Wire codec for ``EventResult`` (1 data words, 1 pointers)."""


def _write_event_batch(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["events"]), 4, 9)
    for item, elem in zip(items, v["events"], strict=True):
        _domain_event_codec.write(item, elem, caps)


def _read_event_batch(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "events": [_domain_event_codec.read(item, caps) for item in s.get_struct_list(0, 4, 9)],
    }


_event_batch_codec = _Codec(0, 1, _write_event_batch, _read_event_batch)
"""Wire codec for ``EventBatch`` (0 data words, 1 pointers)."""


def _write_event_batch_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        items = s.init_struct_list(0, len(v["value"]), 1, 1)
        for item, elem in zip(items, v["value"], strict=True):
            _event_result_codec.write(item, elem, caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown EventBatchReply union member: {kind}")


def _read_event_batch_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": [_event_result_codec.read(item, caps) for item in s.get_struct_list(0, 1, 1)]}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown EventBatchReply union member: {disc}")


_event_batch_reply_codec = _Codec(1, 1, _write_event_batch_reply, _read_event_batch_reply)
"""Wire codec for ``EventBatchReply`` (1 data words, 1 pointers)."""


def _write_event_read_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["after"])
    s.set_u64(0, v["sinceUnixMs"])
    s.set_text_list(1, v["types"])
    s.set_u32(2, v["limit"])


def _read_event_read_request(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "after": s.get_text(0),
        "sinceUnixMs": s.get_u64(0),
        "types": s.get_text_list(1),
        "limit": s.get_u32(2),
    }


_event_read_request_codec = _Codec(2, 2, _write_event_read_request, _read_event_read_request)
"""Wire codec for ``EventReadRequest`` (2 data words, 2 pointers)."""


def _write_event_read_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["events"]), 4, 9)
    for item, elem in zip(items, v["events"], strict=True):
        _domain_event_codec.write(item, elem, caps)
    s.set_text(1, v["cursor"])
    s.set_bool(0, v["more"])
    s.set_text_list(2, v["expiredEventIds"])
    s.set_bool(1, v["truncated"])


def _read_event_read_page(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "events": [_domain_event_codec.read(item, caps) for item in s.get_struct_list(0, 4, 9)],
        "cursor": s.get_text(1),
        "more": s.get_bool(0),
        "expiredEventIds": s.get_text_list(2),
        "truncated": s.get_bool(1),
    }


_event_read_page_codec = _Codec(1, 3, _write_event_read_page, _read_event_read_page)
"""Wire codec for ``EventReadPage`` (1 data words, 3 pointers)."""


def _write_event_read_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _event_read_page_codec.write(s.init_struct(0, 1, 3), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown EventReadReply union member: {kind}")


def _read_event_read_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _event_read_page_codec.read(s.get_struct(0, 1, 3), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown EventReadReply union member: {disc}")


_event_read_reply_codec = _Codec(1, 1, _write_event_read_reply, _read_event_read_reply)
"""Wire codec for ``EventReadReply`` (1 data words, 1 pointers)."""


def _write_job_controller(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("invocation") is not None:
        _job_invocation_codec.write(s.init_struct(0, 3, 8), v["invocation"], caps)
    if v.get("input") is not None:
        if v["input"] is not None:
            s.set_cap(1, caps.export_cap(v["input"]))
    if v.get("output") is not None:
        if v["output"] is not None:
            s.set_cap(2, caps.export_cap(v["output"]))
    if v.get("progress") is not None:
        if v["progress"] is not None:
            s.set_cap(3, caps.export_cap(v["progress"]))
    if v.get("cancel") is not None:
        if v["cancel"] is not None:
            s.set_cap(4, caps.export_cap(v["cancel"]))


def _read_job_controller(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "invocation": _job_invocation_codec.read(s.get_struct(0, 3, 8), caps),
    }
    input = caps.import_cap(s.get_cap_index(1))
    if not (input is None):
        out["input"] = input
    output = caps.import_cap(s.get_cap_index(2))
    if not (output is None):
        out["output"] = output
    progress = caps.import_cap(s.get_cap_index(3))
    if not (progress is None):
        out["progress"] = progress
    cancel = caps.import_cap(s.get_cap_index(4))
    if not (cancel is None):
        out["cancel"] = cancel
    return out


_job_controller_codec = _Codec(0, 5, _write_job_controller, _read_job_controller)
"""Wire codec for ``JobController`` (0 data words, 5 pointers)."""


def _write_head_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["found"])
    if v.get("meta") is not None:
        _object_metadata_codec.write(s.init_struct(0, 2, 6), v["meta"], caps)


def _read_head_ok(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "found": s.get_bool(0),
        "meta": _object_metadata_codec.read(s.get_struct(0, 2, 6), caps),
    }


_head_ok_codec = _Codec(1, 1, _write_head_ok, _read_head_ok)
"""Wire codec for ``HeadOk`` (1 data words, 1 pointers)."""


def _write_head_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _head_ok_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown HeadReply union member: {kind}")


def _read_head_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _head_ok_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown HeadReply union member: {disc}")


_head_reply_codec = _Codec(1, 1, _write_head_reply, _read_head_reply)
"""Wire codec for ``HeadReply`` (1 data words, 1 pointers)."""


def _write_list_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _list_page_codec.write(s.init_struct(0, 1, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ListReply union member: {kind}")


def _read_list_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _list_page_codec.read(s.get_struct(0, 1, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ListReply union member: {disc}")


_list_reply_codec = _Codec(1, 1, _write_list_reply, _read_list_reply)
"""Wire codec for ``ListReply`` (1 data words, 1 pointers)."""


def _write_get_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("meta") is not None:
        _object_metadata_codec.write(s.init_struct(0, 2, 6), v["meta"], caps)
    if v.get("body") is not None:
        if v["body"] is not None:
            s.set_cap(1, caps.export_cap(v["body"]))


def _read_get_ok(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "meta": _object_metadata_codec.read(s.get_struct(0, 2, 6), caps),
    }
    body = caps.import_cap(s.get_cap_index(1))
    if not (body is None):
        out["body"] = body
    return out


_get_ok_codec = _Codec(0, 2, _write_get_ok, _read_get_ok)
"""Wire codec for ``GetOk`` (0 data words, 2 pointers)."""


def _write_get_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _get_ok_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown GetReply union member: {kind}")


def _read_get_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _get_ok_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown GetReply union member: {disc}")


_get_reply_codec = _Codec(1, 1, _write_get_reply, _read_get_reply)
"""Wire codec for ``GetReply`` (1 data words, 1 pointers)."""


def _write_put_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _put_result_codec.write(s.init_struct(0, 3, 5), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown PutReply union member: {kind}")


def _read_put_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _put_result_codec.read(s.get_struct(0, 3, 5), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown PutReply union member: {disc}")


_put_reply_codec = _Codec(1, 1, _write_put_reply, _read_put_reply)
"""Wire codec for ``PutReply`` (1 data words, 1 pointers)."""


def _write_copy_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _copy_result_codec.write(s.init_struct(0, 1, 0), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown CopyReply union member: {kind}")


def _read_copy_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _copy_result_codec.read(s.get_struct(0, 1, 0), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown CopyReply union member: {disc}")


_copy_reply_codec = _Codec(1, 1, _write_copy_reply, _read_copy_reply)
"""Wire codec for ``CopyReply`` (1 data words, 1 pointers)."""


def _write_move_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _move_result_codec.write(s.init_struct(0, 1, 0), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown MoveReply union member: {kind}")


def _read_move_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _move_result_codec.read(s.get_struct(0, 1, 0), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown MoveReply union member: {disc}")


_move_reply_codec = _Codec(1, 1, _write_move_reply, _read_move_reply)
"""Wire codec for ``MoveReply`` (1 data words, 1 pointers)."""


def _write_move_many_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _move_many_page_codec.write(s.init_struct(0, 2, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown MoveManyReply union member: {kind}")


def _read_move_many_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _move_many_page_codec.read(s.get_struct(0, 2, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown MoveManyReply union member: {disc}")


_move_many_reply_codec = _Codec(1, 1, _write_move_many_reply, _read_move_many_reply)
"""Wire codec for ``MoveManyReply`` (1 data words, 1 pointers)."""


def _write_delete_many_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _delete_many_result_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown DeleteManyReply union member: {kind}")


def _read_delete_many_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _delete_many_result_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown DeleteManyReply union member: {disc}")


_delete_many_reply_codec = _Codec(1, 1, _write_delete_many_reply, _read_delete_many_reply)
"""Wire codec for ``DeleteManyReply`` (1 data words, 1 pointers)."""


def _write_head_many_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _head_many_result_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown HeadManyReply union member: {kind}")


def _read_head_many_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _head_many_result_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown HeadManyReply union member: {disc}")


_head_many_reply_codec = _Codec(1, 1, _write_head_many_reply, _read_head_many_reply)
"""Wire codec for ``HeadManyReply`` (1 data words, 1 pointers)."""


def _write_translate_keys_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _translate_keys_result_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown TranslateKeysReply union member: {kind}")


def _read_translate_keys_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _translate_keys_result_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown TranslateKeysReply union member: {disc}")


_translate_keys_reply_codec = _Codec(1, 1, _write_translate_keys_reply, _read_translate_keys_reply)
"""Wire codec for ``TranslateKeysReply`` (1 data words, 1 pointers)."""


def _write_changes_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _changes_page_codec.write(s.init_struct(0, 1, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ChangesReply union member: {kind}")


def _read_changes_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _changes_page_codec.read(s.get_struct(0, 1, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ChangesReply union member: {disc}")


_changes_reply_codec = _Codec(1, 1, _write_changes_reply, _read_changes_reply)
"""Wire codec for ``ChangesReply`` (1 data words, 1 pointers)."""


def _write_empty_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown EmptyReply union member: {kind}")


def _read_empty_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok"}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown EmptyReply union member: {disc}")


_empty_reply_codec = _Codec(1, 1, _write_empty_reply, _read_empty_reply)
"""Wire codec for ``EmptyReply`` (1 data words, 1 pointers)."""


def _write_pull_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_data(0, v["chunk"])
    s.set_bool(0, v["done"])


def _read_pull_ok(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "chunk": s.get_data(0),
        "done": s.get_bool(0),
    }


_pull_ok_codec = _Codec(1, 1, _write_pull_ok, _read_pull_ok)
"""Wire codec for ``PullOk`` (1 data words, 1 pointers)."""


def _write_pull_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _pull_ok_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown PullReply union member: {kind}")


def _read_pull_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _pull_ok_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown PullReply union member: {disc}")


_pull_reply_codec = _Codec(1, 1, _write_pull_reply, _read_pull_reply)
"""Wire codec for ``PullReply`` (1 data words, 1 pointers)."""


def _write_open_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("meta") is not None:
        _object_metadata_codec.write(s.init_struct(0, 2, 6), v["meta"], caps)
    if v.get("body") is not None:
        if v["body"] is not None:
            s.set_cap(1, caps.export_cap(v["body"]))


def _read_open_ok(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "meta": _object_metadata_codec.read(s.get_struct(0, 2, 6), caps),
    }
    body = caps.import_cap(s.get_cap_index(1))
    if not (body is None):
        out["body"] = body
    return out


_open_ok_codec = _Codec(0, 2, _write_open_ok, _read_open_ok)
"""Wire codec for ``OpenOk`` (0 data words, 2 pointers)."""


def _write_open_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _open_ok_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown OpenReply union member: {kind}")


def _read_open_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _open_ok_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown OpenReply union member: {disc}")


_open_reply_codec = _Codec(1, 1, _write_open_reply, _read_open_reply)
"""Wire codec for ``OpenReply`` (1 data words, 1 pointers)."""


def _write_describe_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _plugin_describe_codec.write(s.init_struct(0, 2, 12), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown DescribeReply union member: {kind}")


def _read_describe_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _plugin_describe_codec.read(s.get_struct(0, 2, 12), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown DescribeReply union member: {disc}")


_describe_reply_codec = _Codec(1, 1, _write_describe_reply, _read_describe_reply)
"""Wire codec for ``DescribeReply`` (1 data words, 1 pointers)."""


def _write_handle_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _job_outcome_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown HandleReply union member: {kind}")


def _read_handle_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _job_outcome_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown HandleReply union member: {disc}")


_handle_reply_codec = _Codec(1, 1, _write_handle_reply, _read_handle_reply)
"""Wire codec for ``HandleReply`` (1 data words, 1 pointers)."""


def _write_health_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["ok"])
    s.set_text(0, v["detail"])


def _read_health_ok(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "ok": s.get_bool(0),
        "detail": s.get_text(0),
    }


_health_ok_codec = _Codec(1, 1, _write_health_ok, _read_health_ok)
"""Wire codec for ``HealthOk`` (1 data words, 1 pointers)."""


def _write_health_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _health_ok_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown HealthReply union member: {kind}")


def _read_health_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _health_ok_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown HealthReply union member: {disc}")


_health_reply_codec = _Codec(1, 1, _write_health_reply, _read_health_reply)
"""Wire codec for ``HealthReply`` (1 data words, 1 pointers)."""


def _write_adapter_session_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        if v["value"] is not None:
            s.set_cap(0, caps.export_cap(v["value"]))
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown AdapterSessionReply union member: {kind}")


def _read_adapter_session_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": caps.import_cap(s.get_cap_index(0))}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown AdapterSessionReply union member: {disc}")


_adapter_session_reply_codec = _Codec(1, 1, _write_adapter_session_reply, _read_adapter_session_reply)
"""Wire codec for ``AdapterSessionReply`` (1 data words, 1 pointers)."""


def _write_guest_database_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        if v["value"] is not None:
            s.set_cap(0, caps.export_cap(v["value"]))
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown GuestDatabaseReply union member: {kind}")


def _read_guest_database_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": caps.import_cap(s.get_cap_index(0))}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown GuestDatabaseReply union member: {disc}")


_guest_database_reply_codec = _Codec(1, 1, _write_guest_database_reply, _read_guest_database_reply)
"""Wire codec for ``GuestDatabaseReply`` (1 data words, 1 pointers)."""


def _write_origin_response(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, v["status"])
    items = s.init_struct_list(0, len(v["headers"]), 0, 2)
    for item, elem in zip(items, v["headers"], strict=True):
        _origin_header_codec.write(item, elem, caps)
    if v.get("body") is not None:
        if v["body"] is not None:
            s.set_cap(1, caps.export_cap(v["body"]))


def _read_origin_response(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "status": s.get_u16(0),
        "headers": [_origin_header_codec.read(item, caps) for item in s.get_struct_list(0, 0, 2)],
    }
    body = caps.import_cap(s.get_cap_index(1))
    if not (body is None):
        out["body"] = body
    return out


_origin_response_codec = _Codec(1, 2, _write_origin_response, _read_origin_response)
"""Wire codec for ``OriginResponse`` (1 data words, 2 pointers)."""


def _write_origin_fetch_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _origin_response_codec.write(s.init_struct(0, 1, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown OriginFetchReply union member: {kind}")


def _read_origin_fetch_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _origin_response_codec.read(s.get_struct(0, 1, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown OriginFetchReply union member: {disc}")


_origin_fetch_reply_codec = _Codec(1, 1, _write_origin_fetch_reply, _read_origin_fetch_reply)
"""Wire codec for ``OriginFetchReply`` (1 data words, 1 pointers)."""


def _write_named_database(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    if v.get("database") is not None:
        if v["database"] is not None:
            s.set_cap(1, caps.export_cap(v["database"]))


def _read_named_database(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "name": s.get_text(0),
    }
    database = caps.import_cap(s.get_cap_index(1))
    if not (database is None):
        out["database"] = database
    return out


_named_database_codec = _Codec(0, 2, _write_named_database, _read_named_database)
"""Wire codec for ``NamedDatabase`` (0 data words, 2 pointers)."""


def _write_named_queue(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_text(1, v["queue"])
    if v.get("producer") is not None:
        if v["producer"] is not None:
            s.set_cap(2, caps.export_cap(v["producer"]))


def _read_named_queue(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "name": s.get_text(0),
        "queue": s.get_text(1),
    }
    producer = caps.import_cap(s.get_cap_index(2))
    if not (producer is None):
        out["producer"] = producer
    return out


_named_queue_codec = _Codec(0, 3, _write_named_queue, _read_named_queue)
"""Wire codec for ``NamedQueue`` (0 data words, 3 pointers)."""


def _write_named_bucket(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    if v.get("bucket") is not None:
        if v["bucket"] is not None:
            s.set_cap(1, caps.export_cap(v["bucket"]))


def _read_named_bucket(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "name": s.get_text(0),
    }
    bucket = caps.import_cap(s.get_cap_index(1))
    if not (bucket is None):
        out["bucket"] = bucket
    return out


_named_bucket_codec = _Codec(0, 2, _write_named_bucket, _read_named_bucket)
"""Wire codec for ``NamedBucket`` (0 data words, 2 pointers)."""


def _write_named_metrics_dataset(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    if v.get("dataset") is not None:
        if v["dataset"] is not None:
            s.set_cap(1, caps.export_cap(v["dataset"]))


def _read_named_metrics_dataset(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "name": s.get_text(0),
    }
    dataset = caps.import_cap(s.get_cap_index(1))
    if not (dataset is None):
        out["dataset"] = dataset
    return out


_named_metrics_dataset_codec = _Codec(0, 2, _write_named_metrics_dataset, _read_named_metrics_dataset)
"""Wire codec for ``NamedMetricsDataset`` (0 data words, 2 pointers)."""


def _write_named_kv(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_text(1, v["namespace"])
    if v.get("kv") is not None:
        if v["kv"] is not None:
            s.set_cap(2, caps.export_cap(v["kv"]))


def _read_named_kv(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "name": s.get_text(0),
        "namespace": s.get_text(1),
    }
    kv = caps.import_cap(s.get_cap_index(2))
    if not (kv is None):
        out["kv"] = kv
    return out


_named_kv_codec = _Codec(0, 3, _write_named_kv, _read_named_kv)
"""Wire codec for ``NamedKv`` (0 data words, 3 pointers)."""


def _write_event_consumer_spec(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["eventType"])
    s.set_u32_list(1, v["schemaVersions"])
    s.set_bool(0, v["supportsSuspend"])


def _read_event_consumer_spec(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "eventType": s.get_text(0),
        "schemaVersions": s.get_u32_list(1),
        "supportsSuspend": s.get_bool(0),
    }


_event_consumer_spec_codec = _Codec(1, 2, _write_event_consumer_spec, _read_event_consumer_spec)
"""Wire codec for ``EventConsumerSpec`` (1 data words, 2 pointers)."""


def _write_plugin_capabilities(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16_list(0, [_ord(A.ENTRYPOINTS, v, "Entrypoint") for v in v["entrypoints"]])
    items = s.init_struct_list(1, len(v["consumes"]), 1, 2)
    for item, elem in zip(items, v["consumes"], strict=True):
        _event_consumer_spec_codec.write(item, elem, caps)
    s.set_text_list(2, v["produces"])
    s.set_text_list(3, v["jobs"])
    s.set_text_list(4, v["databases"])
    s.set_text_list(5, v["bindings"])
    s.set_text_list(6, v["queueConsumers"])
    s.set_text_list(7, v["queueProducers"])
    s.set_text_list(8, v["crons"])
    s.set_bool(0, v["sockets"])
    s.set_bool(1, v["webhooks"])


def _read_plugin_capabilities(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "entrypoints": [_from_ord(A.ENTRYPOINTS, v, "Entrypoint") for v in s.get_u16_list(0)],
        "consumes": [_event_consumer_spec_codec.read(item, caps) for item in s.get_struct_list(1, 1, 2)],
        "produces": s.get_text_list(2),
        "jobs": s.get_text_list(3),
        "databases": s.get_text_list(4),
        "bindings": s.get_text_list(5),
        "queueConsumers": s.get_text_list(6),
        "queueProducers": s.get_text_list(7),
        "crons": s.get_text_list(8),
        "sockets": s.get_bool(0),
        "webhooks": s.get_bool(1),
    }


_plugin_capabilities_codec = _Codec(1, 9, _write_plugin_capabilities, _read_plugin_capabilities)
"""Wire codec for ``PluginCapabilities`` (1 data words, 9 pointers)."""


def _write_catalog_capabilities(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["detailByIsbn"])
    s.set_bool(1, v["priceByIsbn"])
    s.set_bool(2, v["priceByAsin"])
    s.set_bool(3, v["detailByProductId"])
    s.set_bool(4, v["qualityOffers"])
    s.set_bool(5, v["seriesListing"])
    s.set_bool(6, v["contributorListing"])
    s.set_bool(7, v["relatedListing"])
    s.set_bool(8, v["feeds"])
    if v.get("personalReads") is not None:
        _personal_fields_codec.write(s.init_struct(0, 1, 0), v["personalReads"], caps)
    if v.get("personalWrites") is not None:
        _personal_fields_codec.write(s.init_struct(1, 1, 0), v["personalWrites"], caps)
    s.set_u16(1, _ord(A.PERSONAL_MATCHS, v["personalMatch"], "PersonalMatch"))
    if v.get("ratingScale") is not None:
        _rating_scale_codec.write(s.init_struct(2, 1, 0), v["ratingScale"], caps)
    s.set_bool(9, v["wantedTitles"])
    s.set_bool(10, v["openTitles"])
    s.set_bool(11, v["storeRecords"])


def _read_catalog_capabilities(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "detailByIsbn": s.get_bool(0),
        "priceByIsbn": s.get_bool(1),
        "priceByAsin": s.get_bool(2),
        "detailByProductId": s.get_bool(3),
        "qualityOffers": s.get_bool(4),
        "seriesListing": s.get_bool(5),
        "contributorListing": s.get_bool(6),
        "relatedListing": s.get_bool(7),
        "feeds": s.get_bool(8),
        "personalReads": _personal_fields_codec.read(s.get_struct(0, 1, 0), caps),
        "personalWrites": _personal_fields_codec.read(s.get_struct(1, 1, 0), caps),
        "personalMatch": _from_ord(A.PERSONAL_MATCHS, s.get_u16(1), "PersonalMatch"),
        "ratingScale": _rating_scale_codec.read(s.get_struct(2, 1, 0), caps),
        "wantedTitles": s.get_bool(9),
        "openTitles": s.get_bool(10),
        "storeRecords": s.get_bool(11),
    }


_catalog_capabilities_codec = _Codec(1, 3, _write_catalog_capabilities, _read_catalog_capabilities)
"""Wire codec for ``CatalogCapabilities`` (1 data words, 3 pointers)."""


def _write_rating_scale(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.RATING_SCALE_KINDS, v["kind"], "RatingScaleKind"))
    s.set_u32(1, v["steps"])
    s.set_bool(16, v["dimensions"])


def _read_rating_scale(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "kind": _from_ord(A.RATING_SCALE_KINDS, s.get_u16(0), "RatingScaleKind"),
        "steps": s.get_u32(1),
        "dimensions": s.get_bool(16),
    }


_rating_scale_codec = _Codec(1, 0, _write_rating_scale, _read_rating_scale)
"""Wire codec for ``RatingScale`` (1 data words, 0 pointers)."""


def _write_personal_title_ref(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["productId"])
    items = s.init_struct_list(1, len(v["identifiers"]), 1, 2)
    for item, elem in zip(items, v["identifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    s.set_text(2, v["storeRef"])


def _read_personal_title_ref(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "productId": s.get_text(0),
        "identifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(1, 1, 2)],
        "storeRef": s.get_text(2),
    }


_personal_title_ref_codec = _Codec(0, 3, _write_personal_title_ref, _read_personal_title_ref)
"""Wire codec for ``PersonalTitleRef`` (0 data words, 3 pointers)."""


def _write_brand(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["id"])
    s.set_text(1, v["name"])
    s.set_text(2, v["bg"])
    s.set_text(3, v["fg"])
    s.set_text(4, v["accent"])
    if v.get("iconUrl") is not None:
        s.set_text(5, v["iconUrl"])


def _read_brand(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "id": s.get_text(0),
        "name": s.get_text(1),
        "bg": s.get_text(2),
        "fg": s.get_text(3),
        "accent": s.get_text(4),
    }
    icon_url = s.get_text(5)
    if not (icon_url == ""):
        out["iconUrl"] = icon_url
    return out


_brand_codec = _Codec(0, 6, _write_brand, _read_brand)
"""Wire codec for ``Brand`` (0 data words, 6 pointers)."""


def _write_config_option(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_text(1, v["label"])
    items = s.init_struct_list(2, len(v["values"]), 0, 2)
    for item, elem in zip(items, v["values"], strict=True):
        _config_option_value_codec.write(item, elem, caps)


def _read_config_option(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "label": s.get_text(1),
        "values": [_config_option_value_codec.read(item, caps) for item in s.get_struct_list(2, 0, 2)],
    }


_config_option_codec = _Codec(0, 3, _write_config_option, _read_config_option)
"""Wire codec for ``ConfigOption`` (0 data words, 3 pointers)."""


def _write_config_option_value(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["id"])
    s.set_text(1, v["label"])


def _read_config_option_value(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "id": s.get_text(0),
        "label": s.get_text(1),
    }


_config_option_value_codec = _Codec(0, 2, _write_config_option_value, _read_config_option_value)
"""Wire codec for ``ConfigOptionValue`` (0 data words, 2 pointers)."""


def _write_cli_schema(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["commands"]), 0, 3)
    for item, elem in zip(items, v["commands"], strict=True):
        _cli_command_spec_codec.write(item, elem, caps)


def _read_cli_schema(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "commands": [_cli_command_spec_codec.read(item, caps) for item in s.get_struct_list(0, 0, 3)],
    }


_cli_schema_codec = _Codec(0, 1, _write_cli_schema, _read_cli_schema)
"""Wire codec for ``CliSchema`` (0 data words, 1 pointers)."""


def _write_cli_command_spec(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    if v.get("about") is not None:
        s.set_text(1, v["about"])
    items = s.init_struct_list(2, len(v["args"]), 1, 5)
    for item, elem in zip(items, v["args"], strict=True):
        _cli_arg_spec_codec.write(item, elem, caps)


def _read_cli_command_spec(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "name": s.get_text(0),
        "args": [_cli_arg_spec_codec.read(item, caps) for item in s.get_struct_list(2, 1, 5)],
    }
    about = s.get_text(1)
    if not (about == ""):
        out["about"] = about
    return out


_cli_command_spec_codec = _Codec(0, 3, _write_cli_command_spec, _read_cli_command_spec)
"""Wire codec for ``CliCommandSpec`` (0 data words, 3 pointers)."""


def _write_cli_arg_spec(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    if v.get("long") is not None:
        s.set_text(1, v["long"])
    if v.get("short") is not None:
        s.set_text(2, v["short"])
    s.set_u16(0, _ord(A.CLI_ARG_KINDS, v["kind"], "CliArgKind"))
    s.set_bool(16, v["required"])
    if v.get("default") is not None:
        s.set_text(3, v["default"])
    if v.get("about") is not None:
        s.set_text(4, v["about"])
    s.set_bool(17, v["positional"])


def _read_cli_arg_spec(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "name": s.get_text(0),
        "kind": _from_ord(A.CLI_ARG_KINDS, s.get_u16(0), "CliArgKind"),
        "required": s.get_bool(16),
        "positional": s.get_bool(17),
    }
    long = s.get_text(1)
    if not (long == ""):
        out["long"] = long
    short = s.get_text(2)
    if not (short == ""):
        out["short"] = short
    default = s.get_text(3)
    if not (default == ""):
        out["default"] = default
    about = s.get_text(4)
    if not (about == ""):
        out["about"] = about
    return out


_cli_arg_spec_codec = _Codec(1, 5, _write_cli_arg_spec, _read_cli_arg_spec)
"""Wire codec for ``CliArgSpec`` (1 data words, 5 pointers)."""


def _write_cli_arg(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_text(1, v["value"])


def _read_cli_arg(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "value": s.get_text(1),
    }


_cli_arg_codec = _Codec(0, 2, _write_cli_arg, _read_cli_arg)
"""Wire codec for ``CliArg`` (0 data words, 2 pointers)."""


def _write_cli_invoke_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["command"])
    items = s.init_struct_list(1, len(v["args"]), 0, 2)
    for item, elem in zip(items, v["args"], strict=True):
        _cli_arg_codec.write(item, elem, caps)


def _read_cli_invoke_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "command": s.get_text(0),
        "args": [_cli_arg_codec.read(item, caps) for item in s.get_struct_list(1, 0, 2)],
    }


_cli_invoke_params_codec = _Codec(0, 2, _write_cli_invoke_params, _read_cli_invoke_params)
"""Wire codec for ``CliInvokeParams`` (0 data words, 2 pointers)."""


def _write_cli_invoke_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_i32(0, v["exitCode"])
    s.set_text(0, v["stdout"])
    s.set_text(1, v["stderr"])
    if v.get("payload") is not None:
        _extensible_config_codec.write(s.init_struct(2, 1, 2), v["payload"], caps)


def _read_cli_invoke_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "exitCode": s.get_i32(0),
        "stdout": s.get_text(0),
        "stderr": s.get_text(1),
        "payload": _extensible_config_codec.read(s.get_struct(2, 1, 2), caps),
    }


_cli_invoke_result_codec = _Codec(1, 3, _write_cli_invoke_result, _read_cli_invoke_result)
"""Wire codec for ``CliInvokeResult`` (1 data words, 3 pointers)."""


def _write_cli_schema_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _cli_schema_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown CliSchemaReply union member: {kind}")


def _read_cli_schema_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _cli_schema_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown CliSchemaReply union member: {disc}")


_cli_schema_reply_codec = _Codec(1, 1, _write_cli_schema_reply, _read_cli_schema_reply)
"""Wire codec for ``CliSchemaReply`` (1 data words, 1 pointers)."""


def _write_cli_invoke_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _cli_invoke_result_codec.write(s.init_struct(0, 1, 3), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown CliInvokeReply union member: {kind}")


def _read_cli_invoke_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _cli_invoke_result_codec.read(s.get_struct(0, 1, 3), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown CliInvokeReply union member: {disc}")


_cli_invoke_reply_codec = _Codec(1, 1, _write_cli_invoke_reply, _read_cli_invoke_reply)
"""Wire codec for ``CliInvokeReply`` (1 data words, 1 pointers)."""


def _write_database_adapter_config(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["pluginDataDir"])
    if v.get("settings") is not None:
        _extensible_config_codec.write(s.init_struct(1, 1, 2), v["settings"], caps)
    if v.get("binding") is not None:
        s.set_text(2, v["binding"])
    if v.get("instanceId") is not None:
        s.set_text(3, v["instanceId"])
    s.set_bool(0, v["openExisting"])


def _read_database_adapter_config(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "pluginDataDir": s.get_text(0),
        "settings": _extensible_config_codec.read(s.get_struct(1, 1, 2), caps),
        "openExisting": s.get_bool(0),
    }
    binding = s.get_text(2)
    if not (binding == ""):
        out["binding"] = binding
    instance_id = s.get_text(3)
    if not (instance_id == ""):
        out["instanceId"] = instance_id
    return out


_database_adapter_config_codec = _Codec(1, 4, _write_database_adapter_config, _read_database_adapter_config)
"""Wire codec for ``DatabaseAdapterConfig`` (1 data words, 4 pointers)."""


def _write_diagnose_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["lines"])


def _read_diagnose_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "lines": s.get_text_list(0),
    }


_diagnose_result_codec = _Codec(0, 1, _write_diagnose_result, _read_diagnose_result)
"""Wire codec for ``DiagnoseResult`` (0 data words, 1 pointers)."""


def _write_diagnose_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _diagnose_result_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown DiagnoseReply union member: {kind}")


def _read_diagnose_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _diagnose_result_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown DiagnoseReply union member: {disc}")


_diagnose_reply_codec = _Codec(1, 1, _write_diagnose_reply, _read_diagnose_reply)
"""Wire codec for ``DiagnoseReply`` (1 data words, 1 pointers)."""


def _write_source_account(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["accountId"])
    s.set_text(1, v["source"])
    s.set_text(2, v["marketplace"])
    if v.get("label") is not None:
        s.set_text(3, v["label"])
    s.set_bool(0, v["scanEnabled"])


def _read_source_account(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "accountId": s.get_text(0),
        "source": s.get_text(1),
        "marketplace": s.get_text(2),
        "scanEnabled": s.get_bool(0),
    }
    label = s.get_text(3)
    if not (label == ""):
        out["label"] = label
    return out


_source_account_codec = _Codec(1, 4, _write_source_account, _read_source_account)
"""Wire codec for ``SourceAccount`` (1 data words, 4 pointers)."""


def _write_login_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["pluginDataDir"])
    s.set_text(1, v["marketplace"])
    if v.get("label") is not None:
        s.set_text(2, v["label"])
    if v.get("email") is not None:
        s.set_text(3, v["email"])
    if v.get("password") is not None:
        s.set_text(4, v["password"])
    s.set_bool(0, v["force"])
    if v.get("callbackBind") is not None:
        s.set_text(5, v["callbackBind"])
    if v.get("callbackIpc") is not None:
        s.set_text(6, v["callbackIpc"])
    if v.get("callbackPublicBase") is not None:
        s.set_text(7, v["callbackPublicBase"])
    s.set_bool(1, v["external"])
    if v.get("responseUrl") is not None:
        s.set_text(8, v["responseUrl"])
    s.set_bool(2, v["showQr"])
    if v.get("timeoutSecs") is not None:
        s.set_u64(1, v["timeoutSecs"])
    if v.get("extra") is not None:
        _extensible_config_codec.write(s.init_struct(9, 1, 2), v["extra"], caps)
    if v.get("signIn") is not None:
        _sign_in_offer_codec.write(s.init_struct(10, 0, 2), v["signIn"], caps)


def _read_login_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "pluginDataDir": s.get_text(0),
        "marketplace": s.get_text(1),
        "force": s.get_bool(0),
        "external": s.get_bool(1),
        "showQr": s.get_bool(2),
        "extra": _extensible_config_codec.read(s.get_struct(9, 1, 2), caps),
        "signIn": _sign_in_offer_codec.read(s.get_struct(10, 0, 2), caps),
    }
    label = s.get_text(2)
    if not (label == ""):
        out["label"] = label
    email = s.get_text(3)
    if not (email == ""):
        out["email"] = email
    password = s.get_text(4)
    if not (password == ""):
        out["password"] = password
    callback_bind = s.get_text(5)
    if not (callback_bind == ""):
        out["callbackBind"] = callback_bind
    callback_ipc = s.get_text(6)
    if not (callback_ipc == ""):
        out["callbackIpc"] = callback_ipc
    callback_public_base = s.get_text(7)
    if not (callback_public_base == ""):
        out["callbackPublicBase"] = callback_public_base
    response_url = s.get_text(8)
    if not (response_url == ""):
        out["responseUrl"] = response_url
    timeout_secs = s.get_u64(1)
    if not (timeout_secs == 0):
        out["timeoutSecs"] = timeout_secs
    return out


_login_params_codec = _Codec(2, 11, _write_login_params, _read_login_params)
"""Wire codec for ``LoginParams`` (2 data words, 11 pointers)."""


def _write_sign_in_offer(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["path"])
    if v.get("origin") is not None:
        s.set_text(1, v["origin"])


def _read_sign_in_offer(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "path": s.get_text(0),
    }
    origin = s.get_text(1)
    if not (origin == ""):
        out["origin"] = origin
    return out


_sign_in_offer_codec = _Codec(0, 2, _write_sign_in_offer, _read_sign_in_offer)
"""Wire codec for ``SignInOffer`` (0 data words, 2 pointers)."""


def _write_sign_in_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["sessionId"])
    s.set_text(1, v["method"])
    s.set_text(2, v["target"])
    items = s.init_struct_list(3, len(v["headers"]), 0, 2)
    for item, elem in zip(items, v["headers"], strict=True):
        _origin_header_codec.write(item, elem, caps)
    s.set_data(4, v["body"])


def _read_sign_in_request(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "sessionId": s.get_text(0),
        "method": s.get_text(1),
        "target": s.get_text(2),
        "headers": [_origin_header_codec.read(item, caps) for item in s.get_struct_list(3, 0, 2)],
        "body": s.get_data(4),
    }


_sign_in_request_codec = _Codec(0, 5, _write_sign_in_request, _read_sign_in_request)
"""Wire codec for ``SignInRequest`` (0 data words, 5 pointers)."""


def _write_sign_in_response(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, v["status"])
    items = s.init_struct_list(0, len(v["headers"]), 0, 2)
    for item, elem in zip(items, v["headers"], strict=True):
        _origin_header_codec.write(item, elem, caps)
    s.set_data(1, v["body"])
    s.set_bool(16, v["finished"])
    items = s.init_struct_list(2, len(v["form"]), 0, 6)
    for item, elem in zip(items, v["form"], strict=True):
        _sign_in_form_codec.write(item, elem, caps)


def _read_sign_in_response(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "status": s.get_u16(0),
        "headers": [_origin_header_codec.read(item, caps) for item in s.get_struct_list(0, 0, 2)],
        "body": s.get_data(1),
        "finished": s.get_bool(16),
        "form": [_sign_in_form_codec.read(item, caps) for item in s.get_struct_list(2, 0, 6)],
    }


_sign_in_response_codec = _Codec(1, 3, _write_sign_in_response, _read_sign_in_response)
"""Wire codec for ``SignInResponse`` (1 data words, 3 pointers)."""


def _write_sign_in_form(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["action"])
    if v.get("note") is not None:
        s.set_text(1, v["note"])
    if v.get("error") is not None:
        s.set_text(2, v["error"])
    items = s.init_struct_list(3, len(v["fields"]), 1, 4)
    for item, elem in zip(items, v["fields"], strict=True):
        _sign_in_field_codec.write(item, elem, caps)
    s.set_text(4, v["submitLabel"])
    if v.get("otherLabel") is not None:
        s.set_text(5, v["otherLabel"])


def _read_sign_in_form(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "action": s.get_text(0),
        "fields": [_sign_in_field_codec.read(item, caps) for item in s.get_struct_list(3, 1, 4)],
        "submitLabel": s.get_text(4),
    }
    note = s.get_text(1)
    if not (note == ""):
        out["note"] = note
    error = s.get_text(2)
    if not (error == ""):
        out["error"] = error
    other_label = s.get_text(5)
    if not (other_label == ""):
        out["otherLabel"] = other_label
    return out


_sign_in_form_codec = _Codec(0, 6, _write_sign_in_form, _read_sign_in_form)
"""Wire codec for ``SignInForm`` (0 data words, 6 pointers)."""


def _write_sign_in_field(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_text(1, v["label"])
    s.set_u16(0, _ord(A.SIGN_IN_FIELD_KINDS, v["kind"], "SignInFieldKind"))
    if v.get("value") is not None:
        s.set_text(2, v["value"])
    items = s.init_struct_list(3, len(v["options"]), 0, 2)
    for item, elem in zip(items, v["options"], strict=True):
        _sign_in_field_option_codec.write(item, elem, caps)


def _read_sign_in_field(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "name": s.get_text(0),
        "label": s.get_text(1),
        "kind": _from_ord(A.SIGN_IN_FIELD_KINDS, s.get_u16(0), "SignInFieldKind"),
        "options": [_sign_in_field_option_codec.read(item, caps) for item in s.get_struct_list(3, 0, 2)],
    }
    value = s.get_text(2)
    if not (value == ""):
        out["value"] = value
    return out


_sign_in_field_codec = _Codec(1, 4, _write_sign_in_field, _read_sign_in_field)
"""Wire codec for ``SignInField`` (1 data words, 4 pointers)."""


def _write_sign_in_field_option(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["value"])
    s.set_text(1, v["label"])


def _read_sign_in_field_option(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "value": s.get_text(0),
        "label": s.get_text(1),
    }


_sign_in_field_option_codec = _Codec(0, 2, _write_sign_in_field_option, _read_sign_in_field_option)
"""Wire codec for ``SignInFieldOption`` (0 data words, 2 pointers)."""


def _write_sign_in_response_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _sign_in_response_codec.write(s.init_struct(0, 1, 3), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown SignInResponseReply union member: {kind}")


def _read_sign_in_response_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _sign_in_response_codec.read(s.get_struct(0, 1, 3), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown SignInResponseReply union member: {disc}")


_sign_in_response_reply_codec = _Codec(1, 1, _write_sign_in_response_reply, _read_sign_in_response_reply)
"""Wire codec for ``SignInResponseReply`` (1 data words, 1 pointers)."""


def _write_login_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("account") is not None:
        _source_account_codec.write(s.init_struct(0, 1, 4), v["account"], caps)
    if v.get("credentials") is not None:
        s.set_data(1, v["credentials"])


def _read_login_result(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "account": _source_account_codec.read(s.get_struct(0, 1, 4), caps),
    }
    credentials = s.get_data(1)
    if not (len(credentials) == 0):
        out["credentials"] = credentials
    return out


_login_result_codec = _Codec(0, 2, _write_login_result, _read_login_result)
"""Wire codec for ``LoginResult`` (0 data words, 2 pointers)."""


def _write_login_start_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["sessionId"])
    s.set_text(1, v["url"])


def _read_login_start_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "sessionId": s.get_text(0),
        "url": s.get_text(1),
    }


_login_start_result_codec = _Codec(0, 2, _write_login_start_result, _read_login_start_result)
"""Wire codec for ``LoginStartResult`` (0 data words, 2 pointers)."""


def _write_login_complete_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["sessionId"])


def _read_login_complete_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "sessionId": s.get_text(0),
    }


_login_complete_params_codec = _Codec(0, 1, _write_login_complete_params, _read_login_complete_params)
"""Wire codec for ``LoginCompleteParams`` (0 data words, 1 pointers)."""


def _write_login_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _login_result_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown LoginReply union member: {kind}")


def _read_login_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _login_result_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown LoginReply union member: {disc}")


_login_reply_codec = _Codec(1, 1, _write_login_reply, _read_login_reply)
"""Wire codec for ``LoginReply`` (1 data words, 1 pointers)."""


def _write_login_start_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _login_start_result_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown LoginStartReply union member: {kind}")


def _read_login_start_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _login_start_result_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown LoginStartReply union member: {disc}")


_login_start_reply_codec = _Codec(1, 1, _write_login_start_reply, _read_login_start_reply)
"""Wire codec for ``LoginStartReply`` (1 data words, 1 pointers)."""


def _write_account_credential(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["accountId"])
    s.set_data(1, v["credentials"])
    s.set_bool(0, v["refreshKeptElsewhere"])


def _read_account_credential(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "accountId": s.get_text(0),
        "credentials": s.get_data(1),
        "refreshKeptElsewhere": s.get_bool(0),
    }


_account_credential_codec = _Codec(1, 2, _write_account_credential, _read_account_credential)
"""Wire codec for ``AccountCredential`` (1 data words, 2 pointers)."""


def _write_scan_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["pluginDataDir"])
    s.set_text(1, v["accountId"])
    s.set_u32(0, v["pageSize"])
    s.set_bool(32, v["importEpisodes"])
    s.set_bool(33, v["importPlusTitles"])
    if v.get("credential") is not None:
        _account_credential_codec.write(s.init_struct(2, 1, 2), v["credential"], caps)
    s.set_text(3, v["cursor"])
    s.set_text(4, v["syncToken"])


def _read_scan_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "pluginDataDir": s.get_text(0),
        "accountId": s.get_text(1),
        "pageSize": s.get_u32(0),
        "importEpisodes": s.get_bool(32),
        "importPlusTitles": s.get_bool(33),
        "credential": _account_credential_codec.read(s.get_struct(2, 1, 2), caps),
        "cursor": s.get_text(3),
        "syncToken": s.get_text(4),
    }


_scan_params_codec = _Codec(1, 5, _write_scan_params, _read_scan_params)
"""Wire codec for ``ScanParams`` (1 data words, 5 pointers)."""


def _write_media_support(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16_list(0, [_ord(A.WORK_KINDS, v, "WorkKind") for v in v["workKinds"]])
    s.set_u16_list(1, [_ord(A.MEDIA_KINDS, v, "MediaKind") for v in v["lists"]])
    s.set_u16_list(2, [_ord(A.MEDIA_KINDS, v, "MediaKind") for v in v["fetches"]])


def _read_media_support(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "workKinds": [_from_ord(A.WORK_KINDS, v, "WorkKind") for v in s.get_u16_list(0)],
        "lists": [_from_ord(A.MEDIA_KINDS, v, "MediaKind") for v in s.get_u16_list(1)],
        "fetches": [_from_ord(A.MEDIA_KINDS, v, "MediaKind") for v in s.get_u16_list(2)],
    }


_media_support_codec = _Codec(0, 3, _write_media_support, _read_media_support)
"""Wire codec for ``MediaSupport`` (0 data words, 3 pointers)."""


def _write_identifier(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.IDENTIFIER_SCHEMES, v["scheme"], "IdentifierScheme"))
    s.set_text(0, v["value"])
    if v.get("marketplace") is not None:
        s.set_text(1, v["marketplace"])


def _read_identifier(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "scheme": _from_ord(A.IDENTIFIER_SCHEMES, s.get_u16(0), "IdentifierScheme"),
        "value": s.get_text(0),
    }
    marketplace = s.get_text(1)
    if not (marketplace == ""):
        out["marketplace"] = marketplace
    return out


_identifier_codec = _Codec(1, 2, _write_identifier, _read_identifier)
"""Wire codec for ``Identifier`` (1 data words, 2 pointers)."""


def _write_credit(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_u16(0, _ord(A.CREDIT_ROLES, v["role"], "CreditRole"))
    s.set_u16(1, _ord(A.CREDIT_LEVELS, v["level"], "CreditLevel"))
    if v.get("storeContributorId") is not None:
        s.set_text(1, v["storeContributorId"])


def _read_credit(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "name": s.get_text(0),
        "role": _from_ord(A.CREDIT_ROLES, s.get_u16(0), "CreditRole"),
        "level": _from_ord(A.CREDIT_LEVELS, s.get_u16(1), "CreditLevel"),
    }
    store_contributor_id = s.get_text(1)
    if not (store_contributor_id == ""):
        out["storeContributorId"] = store_contributor_id
    return out


_credit_codec = _Codec(1, 2, _write_credit, _read_credit)
"""Wire codec for ``Credit`` (1 data words, 2 pointers)."""


def _write_genre_label_piece(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    if v.get("sourceId") is not None:
        s.set_text(1, v["sourceId"])


def _read_genre_label_piece(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "name": s.get_text(0),
    }
    source_id = s.get_text(1)
    if not (source_id == ""):
        out["sourceId"] = source_id
    return out


_genre_label_piece_codec = _Codec(0, 2, _write_genre_label_piece, _read_genre_label_piece)
"""Wire codec for ``GenreLabelPiece`` (0 data words, 2 pointers)."""


def _write_genre_label(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["path"]), 0, 2)
    for item, elem in zip(items, v["path"], strict=True):
        _genre_label_piece_codec.write(item, elem, caps)


def _read_genre_label(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "path": [_genre_label_piece_codec.read(item, caps) for item in s.get_struct_list(0, 0, 2)],
    }


_genre_label_codec = _Codec(0, 1, _write_genre_label, _read_genre_label)
"""Wire codec for ``GenreLabel`` (0 data words, 1 pointers)."""


def _write_series_entry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    if v.get("position") is not None:
        s.set_text(1, v["position"])
    if v.get("storeSeriesId") is not None:
        s.set_text(2, v["storeSeriesId"])


def _read_series_entry(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "name": s.get_text(0),
    }
    position = s.get_text(1)
    if not (position == ""):
        out["position"] = position
    store_series_id = s.get_text(2)
    if not (store_series_id == ""):
        out["storeSeriesId"] = store_series_id
    return out


_series_entry_codec = _Codec(0, 3, _write_series_entry, _read_series_entry)
"""Wire codec for ``SeriesEntry`` (0 data words, 3 pointers)."""


def _write_scan_book(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["accountId"])
    s.set_text(1, v["productId"])
    s.set_text(2, v["title"])
    if v.get("marketplace") is not None:
        s.set_text(3, v["marketplace"])
    if v.get("publisher") is not None:
        s.set_text(4, v["publisher"])
    if v.get("lengthMinutes") is not None:
        s.set_i64(0, v["lengthMinutes"])
    if v.get("subtitle") is not None:
        s.set_text(5, v["subtitle"])
    s.set_u16(4, _ord(A.WORK_KINDS, v["workKind"], "WorkKind"))
    s.set_u16(5, _ord(A.EXPRESSION_KINDS, v["expressionKind"], "ExpressionKind"))
    s.set_u16(6, _ord(A.MEDIA_KINDS, v["mediaKind"], "MediaKind"))
    items = s.init_struct_list(6, len(v["identifiers"]), 1, 2)
    for item, elem in zip(items, v["identifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    items = s.init_struct_list(7, len(v["credits"]), 1, 2)
    for item, elem in zip(items, v["credits"], strict=True):
        _credit_codec.write(item, elem, caps)
    items = s.init_struct_list(8, len(v["seriesEntries"]), 0, 3)
    for item, elem in zip(items, v["seriesEntries"], strict=True):
        _series_entry_codec.write(item, elem, caps)
    if v.get("parentProductId") is not None:
        s.set_text(9, v["parentProductId"])
    if v.get("language") is not None:
        s.set_text(10, v["language"])
    s.set_u16(7, _ord(A.ABRIDGEMENTS, v["abridgement"], "Abridgement"))
    if v.get("publishedAt") is not None:
        s.set_text(11, v["publishedAt"])
    if v.get("purchasedAt") is not None:
        s.set_text(12, v["purchasedAt"])
    items = s.init_struct_list(13, len(v["genres"]), 0, 1)
    for item, elem in zip(items, v["genres"], strict=True):
        _genre_label_codec.write(item, elem, caps)
    s.set_u16(8, _ord(A.EXPLICITNESSS, v["explicitness"], "Explicitness"))
    if v.get("description") is not None:
        s.set_text(14, v["description"])
    s.set_u16(9, _ord(A.SCAN_ENTITLEMENTS, v["entitlement"], "ScanEntitlement"))
    s.set_u16(10, _ord(A.HOLDING_ACCESSS, v["access"], "HoldingAccess"))
    if v.get("coverUrl") is not None:
        s.set_text(15, v["coverUrl"])


def _read_scan_book(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "accountId": s.get_text(0),
        "productId": s.get_text(1),
        "title": s.get_text(2),
        "workKind": _from_ord(A.WORK_KINDS, s.get_u16(4), "WorkKind"),
        "expressionKind": _from_ord(A.EXPRESSION_KINDS, s.get_u16(5), "ExpressionKind"),
        "mediaKind": _from_ord(A.MEDIA_KINDS, s.get_u16(6), "MediaKind"),
        "identifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(6, 1, 2)],
        "credits": [_credit_codec.read(item, caps) for item in s.get_struct_list(7, 1, 2)],
        "seriesEntries": [_series_entry_codec.read(item, caps) for item in s.get_struct_list(8, 0, 3)],
        "abridgement": _from_ord(A.ABRIDGEMENTS, s.get_u16(7), "Abridgement"),
        "genres": [_genre_label_codec.read(item, caps) for item in s.get_struct_list(13, 0, 1)],
        "explicitness": _from_ord(A.EXPLICITNESSS, s.get_u16(8), "Explicitness"),
        "entitlement": _from_ord(A.SCAN_ENTITLEMENTS, s.get_u16(9), "ScanEntitlement"),
        "access": _from_ord(A.HOLDING_ACCESSS, s.get_u16(10), "HoldingAccess"),
    }
    marketplace = s.get_text(3)
    if not (marketplace == ""):
        out["marketplace"] = marketplace
    publisher = s.get_text(4)
    if not (publisher == ""):
        out["publisher"] = publisher
    length_minutes = s.get_i64(0)
    if not (length_minutes == 0):
        out["lengthMinutes"] = length_minutes
    subtitle = s.get_text(5)
    if not (subtitle == ""):
        out["subtitle"] = subtitle
    parent_product_id = s.get_text(9)
    if not (parent_product_id == ""):
        out["parentProductId"] = parent_product_id
    language = s.get_text(10)
    if not (language == ""):
        out["language"] = language
    published_at = s.get_text(11)
    if not (published_at == ""):
        out["publishedAt"] = published_at
    purchased_at = s.get_text(12)
    if not (purchased_at == ""):
        out["purchasedAt"] = purchased_at
    description = s.get_text(14)
    if not (description == ""):
        out["description"] = description
    cover_url = s.get_text(15)
    if not (cover_url == ""):
        out["coverUrl"] = cover_url
    return out


_scan_book_codec = _Codec(3, 16, _write_scan_book, _read_scan_book)
"""Wire codec for ``ScanBook`` (3 data words, 16 pointers)."""


def _write_scan_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["books"]), 3, 16)
    for item, elem in zip(items, v["books"], strict=True):
        _scan_book_codec.write(item, elem, caps)
    s.set_text_list(1, v["removed"])
    s.set_text(2, v["nextCursor"])
    s.set_text(3, v["syncToken"])
    s.set_bool(0, v["complete"])
    s.set_u32(1, v["storePages"])
    if v.get("refreshedCredentials") is not None:
        s.set_data(4, v["refreshedCredentials"])


def _read_scan_page(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "books": [_scan_book_codec.read(item, caps) for item in s.get_struct_list(0, 3, 16)],
        "removed": s.get_text_list(1),
        "nextCursor": s.get_text(2),
        "syncToken": s.get_text(3),
        "complete": s.get_bool(0),
        "storePages": s.get_u32(1),
    }
    refreshed_credentials = s.get_data(4)
    if not (len(refreshed_credentials) == 0):
        out["refreshedCredentials"] = refreshed_credentials
    return out


_scan_page_codec = _Codec(1, 5, _write_scan_page, _read_scan_page)
"""Wire codec for ``ScanPage`` (1 data words, 5 pointers)."""


def _write_scan_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _scan_page_codec.write(s.init_struct(0, 1, 5), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ScanReply union member: {kind}")


def _read_scan_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _scan_page_codec.read(s.get_struct(0, 1, 5), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ScanReply union member: {disc}")


_scan_reply_codec = _Codec(1, 1, _write_scan_reply, _read_scan_reply)
"""Wire codec for ``ScanReply`` (1 data words, 1 pointers)."""


def _write_fetch_options(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["downloadCover"])
    s.set_bool(1, v["downloadPdf"])
    s.set_text(0, v["coverSize"])
    s.set_text(1, v["chapterLayout"])
    s.set_bool(2, v["downloadClipsBookmarks"])
    s.set_bool(3, v["retainAaxFile"])
    s.set_u32(1, v["downloadSpeedLimitKbps"])
    s.set_bool(4, v["saveMetadataJson"])
    s.set_bool(5, v["recordsOnly"])


def _read_fetch_options(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "downloadCover": s.get_bool(0),
        "downloadPdf": s.get_bool(1),
        "coverSize": s.get_text(0),
        "chapterLayout": s.get_text(1),
        "downloadClipsBookmarks": s.get_bool(2),
        "retainAaxFile": s.get_bool(3),
        "downloadSpeedLimitKbps": s.get_u32(1),
        "saveMetadataJson": s.get_bool(4),
        "recordsOnly": s.get_bool(5),
    }


_fetch_options_codec = _Codec(1, 2, _write_fetch_options, _read_fetch_options)
"""Wire codec for ``FetchOptions`` (1 data words, 2 pointers)."""


def _write_fetch_title_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["pluginDataDir"])
    s.set_text(1, v["accountId"])
    s.set_text(2, v["titleId"])
    if v.get("credentials") is not None:
        s.set_data(3, v["credentials"])
    if v.get("sourceConfig") is not None:
        _extensible_config_codec.write(s.init_struct(4, 1, 2), v["sourceConfig"], caps)
    if v.get("fetch") is not None:
        _fetch_options_codec.write(s.init_struct(5, 1, 2), v["fetch"], caps)
    s.set_bool(0, v["refreshKeptElsewhere"])
    items = s.init_struct_list(6, len(v["resume"]), 1, 2)
    for item, elem in zip(items, v["resume"], strict=True):
        _fetch_resume_codec.write(item, elem, caps)
    items = s.init_struct_list(7, len(v["accountPermissions"]), 0, 2)
    for item, elem in zip(items, v["accountPermissions"], strict=True):
        _account_permission_grant_codec.write(item, elem, caps)


def _read_fetch_title_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "pluginDataDir": s.get_text(0),
        "accountId": s.get_text(1),
        "titleId": s.get_text(2),
        "sourceConfig": _extensible_config_codec.read(s.get_struct(4, 1, 2), caps),
        "fetch": _fetch_options_codec.read(s.get_struct(5, 1, 2), caps),
        "refreshKeptElsewhere": s.get_bool(0),
        "resume": [_fetch_resume_codec.read(item, caps) for item in s.get_struct_list(6, 1, 2)],
        "accountPermissions": [_account_permission_grant_codec.read(item, caps) for item in s.get_struct_list(7, 0, 2)],
    }
    credentials = s.get_data(3)
    if not (len(credentials) == 0):
        out["credentials"] = credentials
    return out


_fetch_title_params_codec = _Codec(1, 8, _write_fetch_title_params, _read_fetch_title_params)
"""Wire codec for ``FetchTitleParams`` (1 data words, 8 pointers)."""


def _write_account_permission_grant(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["permission"])
    s.set_text(1, v["service"])


def _read_account_permission_grant(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "permission": s.get_text(0),
        "service": s.get_text(1),
    }


_account_permission_grant_codec = _Codec(0, 2, _write_account_permission_grant, _read_account_permission_grant)
"""Wire codec for ``AccountPermissionGrant`` (0 data words, 2 pointers)."""


def _write_fetch_resume(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_u64(0, v["offset"])
    if v.get("validator") is not None:
        s.set_text(1, v["validator"])


def _read_fetch_resume(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "key": s.get_text(0),
        "offset": s.get_u64(0),
    }
    validator = s.get_text(1)
    if not (validator == ""):
        out["validator"] = validator
    return out


_fetch_resume_codec = _Codec(1, 2, _write_fetch_resume, _read_fetch_resume)
"""Wire codec for ``FetchResume`` (1 data words, 2 pointers)."""


def _write_chapter_marker(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["title"])
    s.set_u64(0, v["startMs"])


def _read_chapter_marker(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "title": s.get_text(0),
        "startMs": s.get_u64(0),
    }


_chapter_marker_codec = _Codec(1, 1, _write_chapter_marker, _read_chapter_marker)
"""Wire codec for ``ChapterMarker`` (1 data words, 1 pointers)."""


def _write_source_accounts(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["accounts"]), 1, 4)
    for item, elem in zip(items, v["accounts"], strict=True):
        _source_account_codec.write(item, elem, caps)


def _read_source_accounts(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "accounts": [_source_account_codec.read(item, caps) for item in s.get_struct_list(0, 1, 4)],
    }


_source_accounts_codec = _Codec(0, 1, _write_source_accounts, _read_source_accounts)
"""Wire codec for ``SourceAccounts`` (0 data words, 1 pointers)."""


def _write_source_accounts_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _source_accounts_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown SourceAccountsReply union member: {kind}")


def _read_source_accounts_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _source_accounts_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown SourceAccountsReply union member: {disc}")


_source_accounts_reply_codec = _Codec(1, 1, _write_source_accounts_reply, _read_source_accounts_reply)
"""Wire codec for ``SourceAccountsReply`` (1 data words, 1 pointers)."""


def _write_search_catalog_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["query"])
    s.set_text(1, v["region"])
    s.set_u32(0, v["limit"])
    s.set_u32(1, v["page"])
    s.set_u16(4, _ord(A.CATALOG_SORTS, v["sort"], "CatalogSort"))
    s.set_u16(5, _ord(A.CATALOG_FIELDS, v["field"], "CatalogField"))
    if v.get("language") is not None:
        s.set_text(2, v["language"])


def _read_search_catalog_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "query": s.get_text(0),
        "region": s.get_text(1),
        "limit": s.get_u32(0),
        "page": s.get_u32(1),
        "sort": _from_ord(A.CATALOG_SORTS, s.get_u16(4), "CatalogSort"),
        "field": _from_ord(A.CATALOG_FIELDS, s.get_u16(5), "CatalogField"),
    }
    language = s.get_text(2)
    if not (language == ""):
        out["language"] = language
    return out


_search_catalog_params_codec = _Codec(2, 3, _write_search_catalog_params, _read_search_catalog_params)
"""Wire codec for ``SearchCatalogParams`` (2 data words, 3 pointers)."""


def _write_expand_candidates_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["source"])
    s.set_text(1, v["productId"])
    s.set_text(2, v["title"])
    if v.get("authors") is not None:
        s.set_text(3, v["authors"])
    if v.get("narrators") is not None:
        s.set_text(4, v["narrators"])
    if v.get("series") is not None:
        s.set_text(5, v["series"])
    if v.get("seriesAsin") is not None:
        s.set_text(6, v["seriesAsin"])
    if v.get("asin") is not None:
        s.set_text(7, v["asin"])
    if v.get("isbn") is not None:
        s.set_text(8, v["isbn"])
    s.set_text(9, v["region"])
    s.set_u32(0, v["limit"])


def _read_expand_candidates_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "source": s.get_text(0),
        "productId": s.get_text(1),
        "title": s.get_text(2),
        "region": s.get_text(9),
        "limit": s.get_u32(0),
    }
    authors = s.get_text(3)
    if not (authors == ""):
        out["authors"] = authors
    narrators = s.get_text(4)
    if not (narrators == ""):
        out["narrators"] = narrators
    series = s.get_text(5)
    if not (series == ""):
        out["series"] = series
    series_asin = s.get_text(6)
    if not (series_asin == ""):
        out["seriesAsin"] = series_asin
    asin = s.get_text(7)
    if not (asin == ""):
        out["asin"] = asin
    isbn = s.get_text(8)
    if not (isbn == ""):
        out["isbn"] = isbn
    return out


_expand_candidates_params_codec = _Codec(1, 10, _write_expand_candidates_params, _read_expand_candidates_params)
"""Wire codec for ``ExpandCandidatesParams`` (1 data words, 10 pointers)."""


def _write_purchase_hint_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("productId") is not None:
        s.set_text(0, v["productId"])
    if v.get("title") is not None:
        s.set_text(1, v["title"])
    if v.get("authors") is not None:
        s.set_text(2, v["authors"])
    if v.get("asin") is not None:
        s.set_text(3, v["asin"])
    if v.get("isbn") is not None:
        s.set_text(4, v["isbn"])
    s.set_text(5, v["region"])
    s.set_bool(0, v["withPrice"])
    s.set_u16(1, _ord(A.PRICE_LOOKUPS, v["lookup"], "PriceLookup"))


def _read_purchase_hint_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "region": s.get_text(5),
        "withPrice": s.get_bool(0),
        "lookup": _from_ord(A.PRICE_LOOKUPS, s.get_u16(1), "PriceLookup"),
    }
    product_id = s.get_text(0)
    if not (product_id == ""):
        out["productId"] = product_id
    title = s.get_text(1)
    if not (title == ""):
        out["title"] = title
    authors = s.get_text(2)
    if not (authors == ""):
        out["authors"] = authors
    asin = s.get_text(3)
    if not (asin == ""):
        out["asin"] = asin
    isbn = s.get_text(4)
    if not (isbn == ""):
        out["isbn"] = isbn
    return out


_purchase_hint_params_codec = _Codec(1, 6, _write_purchase_hint_params, _read_purchase_hint_params)
"""Wire codec for ``PurchaseHintParams`` (1 data words, 6 pointers)."""


def _write_list_deals_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("limit") is not None:
        s.set_u32(0, v["limit"])


def _read_list_deals_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    limit = s.get_u32(0)
    if not (limit == 0):
        out["limit"] = limit
    return out


_list_deals_params_codec = _Codec(1, 0, _write_list_deals_params, _read_list_deals_params)
"""Wire codec for ``ListDealsParams`` (1 data words, 0 pointers)."""


def _write_catalog_detail_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["productId"])
    if v.get("isbn") is not None:
        s.set_text(1, v["isbn"])


def _read_catalog_detail_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "productId": s.get_text(0),
    }
    isbn = s.get_text(1)
    if not (isbn == ""):
        out["isbn"] = isbn
    return out


_catalog_detail_params_codec = _Codec(0, 2, _write_catalog_detail_params, _read_catalog_detail_params)
"""Wire codec for ``CatalogDetailParams`` (0 data words, 2 pointers)."""


def _write_revoke_account_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["accountId"])
    if v.get("credentials") is not None:
        s.set_data(1, v["credentials"])


def _read_revoke_account_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "accountId": s.get_text(0),
    }
    credentials = s.get_data(1)
    if not (len(credentials) == 0):
        out["credentials"] = credentials
    return out


_revoke_account_params_codec = _Codec(0, 2, _write_revoke_account_params, _read_revoke_account_params)
"""Wire codec for ``RevokeAccountParams`` (0 data words, 2 pointers)."""


def _write_catalog_hit(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["productId"])
    s.set_text(1, v["title"])
    if v.get("url") is not None:
        s.set_text(2, v["url"])
    if v.get("coverUrl") is not None:
        s.set_text(3, v["coverUrl"])
    s.set_text(4, v["origin"])
    if v.get("subtitle") is not None:
        s.set_text(5, v["subtitle"])
    if v.get("description") is not None:
        s.set_text(6, v["description"])
    if v.get("publisher") is not None:
        s.set_text(7, v["publisher"])
    if v.get("lengthMinutes") is not None:
        s.set_i64(0, v["lengthMinutes"])
    if v.get("publishedAt") is not None:
        s.set_text(8, v["publishedAt"])
    items = s.init_struct_list(9, len(v["genres"]), 0, 1)
    for item, elem in zip(items, v["genres"], strict=True):
        _genre_label_codec.write(item, elem, caps)
    if v.get("language") is not None:
        s.set_text(10, v["language"])
    if v.get("priceCents") is not None:
        s.set_i64(1, v["priceCents"])
    if v.get("currency") is not None:
        s.set_text(11, v["currency"])
    if v.get("priceLabel") is not None:
        s.set_text(12, v["priceLabel"])
    if v.get("ratingOverall") is not None:
        s.set_f64(2, v["ratingOverall"])
    if v.get("ratingCount") is not None:
        s.set_i64(3, v["ratingCount"])
    s.set_u16(16, _ord(A.ABRIDGEMENTS, v["abridgement"], "Abridgement"))
    s.set_u16(17, _ord(A.WORK_KINDS, v["workKind"], "WorkKind"))
    s.set_u16(18, _ord(A.EXPRESSION_KINDS, v["expressionKind"], "ExpressionKind"))
    s.set_u16(19, _ord(A.MEDIA_KINDS, v["mediaKind"], "MediaKind"))
    items = s.init_struct_list(13, len(v["identifiers"]), 1, 2)
    for item, elem in zip(items, v["identifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    items = s.init_struct_list(14, len(v["credits"]), 1, 2)
    for item, elem in zip(items, v["credits"], strict=True):
        _credit_codec.write(item, elem, caps)
    items = s.init_struct_list(15, len(v["seriesEntries"]), 0, 3)
    for item, elem in zip(items, v["seriesEntries"], strict=True):
        _series_entry_codec.write(item, elem, caps)
    if v.get("parentProductId") is not None:
        s.set_text(16, v["parentProductId"])
    if v.get("rankHint") is not None:
        s.set_u32(10, v["rankHint"])
    s.set_u16(22, _ord(A.EXPLICITNESSS, v["explicitness"], "Explicitness"))
    if v.get("sampleUrl") is not None:
        s.set_text(17, v["sampleUrl"])
    if v.get("regularPriceCents") is not None:
        s.set_i64(6, v["regularPriceCents"])
    if v.get("regularPriceLabel") is not None:
        s.set_text(18, v["regularPriceLabel"])
    if v.get("saleEndsAt") is not None:
        s.set_text(19, v["saleEndsAt"])
    if v.get("creditPrice") is not None:
        s.set_i64(7, v["creditPrice"])
    if v.get("creditSale") is not None:
        s.set_u16(23, _ord(A.CREDIT_SALES, v["creditSale"], "CreditSale"))
    if v.get("memberPriceCents") is not None:
        s.set_i64(8, v["memberPriceCents"])
    if v.get("memberPriceLabel") is not None:
        s.set_text(20, v["memberPriceLabel"])


def _read_catalog_hit(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "productId": s.get_text(0),
        "title": s.get_text(1),
        "origin": s.get_text(4),
        "genres": [_genre_label_codec.read(item, caps) for item in s.get_struct_list(9, 0, 1)],
        "abridgement": _from_ord(A.ABRIDGEMENTS, s.get_u16(16), "Abridgement"),
        "workKind": _from_ord(A.WORK_KINDS, s.get_u16(17), "WorkKind"),
        "expressionKind": _from_ord(A.EXPRESSION_KINDS, s.get_u16(18), "ExpressionKind"),
        "mediaKind": _from_ord(A.MEDIA_KINDS, s.get_u16(19), "MediaKind"),
        "identifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(13, 1, 2)],
        "credits": [_credit_codec.read(item, caps) for item in s.get_struct_list(14, 1, 2)],
        "seriesEntries": [_series_entry_codec.read(item, caps) for item in s.get_struct_list(15, 0, 3)],
        "explicitness": _from_ord(A.EXPLICITNESSS, s.get_u16(22), "Explicitness"),
    }
    url = s.get_text(2)
    if not (url == ""):
        out["url"] = url
    cover_url = s.get_text(3)
    if not (cover_url == ""):
        out["coverUrl"] = cover_url
    subtitle = s.get_text(5)
    if not (subtitle == ""):
        out["subtitle"] = subtitle
    description = s.get_text(6)
    if not (description == ""):
        out["description"] = description
    publisher = s.get_text(7)
    if not (publisher == ""):
        out["publisher"] = publisher
    length_minutes = s.get_i64(0)
    if not (length_minutes == 0):
        out["lengthMinutes"] = length_minutes
    published_at = s.get_text(8)
    if not (published_at == ""):
        out["publishedAt"] = published_at
    language = s.get_text(10)
    if not (language == ""):
        out["language"] = language
    price_cents = s.get_i64(1)
    if not (price_cents == 0):
        out["priceCents"] = price_cents
    currency = s.get_text(11)
    if not (currency == ""):
        out["currency"] = currency
    price_label = s.get_text(12)
    if not (price_label == ""):
        out["priceLabel"] = price_label
    rating_overall = s.get_f64(2)
    if not (rating_overall == 0):
        out["ratingOverall"] = rating_overall
    rating_count = s.get_i64(3)
    if not (rating_count == 0):
        out["ratingCount"] = rating_count
    parent_product_id = s.get_text(16)
    if not (parent_product_id == ""):
        out["parentProductId"] = parent_product_id
    rank_hint = s.get_u32(10)
    if not (rank_hint == 0):
        out["rankHint"] = rank_hint
    sample_url = s.get_text(17)
    if not (sample_url == ""):
        out["sampleUrl"] = sample_url
    regular_price_cents = s.get_i64(6)
    if not (regular_price_cents == 0):
        out["regularPriceCents"] = regular_price_cents
    regular_price_label = s.get_text(18)
    if not (regular_price_label == ""):
        out["regularPriceLabel"] = regular_price_label
    sale_ends_at = s.get_text(19)
    if not (sale_ends_at == ""):
        out["saleEndsAt"] = sale_ends_at
    credit_price = s.get_i64(7)
    if not (credit_price == 0):
        out["creditPrice"] = credit_price
    credit_sale = _from_ord(A.CREDIT_SALES, s.get_u16(23), "CreditSale")
    if not (credit_sale == "unknown"):
        out["creditSale"] = credit_sale
    member_price_cents = s.get_i64(8)
    if not (member_price_cents == 0):
        out["memberPriceCents"] = member_price_cents
    member_price_label = s.get_text(20)
    if not (member_price_label == ""):
        out["memberPriceLabel"] = member_price_label
    return out


_catalog_hit_codec = _Codec(9, 21, _write_catalog_hit, _read_catalog_hit)
"""Wire codec for ``CatalogHit`` (9 data words, 21 pointers)."""


def _write_catalog_hits(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["hits"]), 9, 21)
    for item, elem in zip(items, v["hits"], strict=True):
        _catalog_hit_codec.write(item, elem, caps)


def _read_catalog_hits(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "hits": [_catalog_hit_codec.read(item, caps) for item in s.get_struct_list(0, 9, 21)],
    }


_catalog_hits_codec = _Codec(0, 1, _write_catalog_hits, _read_catalog_hits)
"""Wire codec for ``CatalogHits`` (0 data words, 1 pointers)."""


def _write_catalog_hits_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _catalog_hits_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown CatalogHitsReply union member: {kind}")


def _read_catalog_hits_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _catalog_hits_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown CatalogHitsReply union member: {disc}")


_catalog_hits_reply_codec = _Codec(1, 1, _write_catalog_hits_reply, _read_catalog_hits_reply)
"""Wire codec for ``CatalogHitsReply`` (1 data words, 1 pointers)."""


def _write_catalog_detail(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["found"])
    if v.get("hit") is not None:
        _catalog_hit_codec.write(s.init_struct(0, 9, 21), v["hit"], caps)


def _read_catalog_detail(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "found": s.get_bool(0),
        "hit": _catalog_hit_codec.read(s.get_struct(0, 9, 21), caps),
    }


_catalog_detail_codec = _Codec(1, 1, _write_catalog_detail, _read_catalog_detail)
"""Wire codec for ``CatalogDetail`` (1 data words, 1 pointers)."""


def _write_catalog_detail_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _catalog_detail_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown CatalogDetailReply union member: {kind}")


def _read_catalog_detail_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _catalog_detail_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown CatalogDetailReply union member: {disc}")


_catalog_detail_reply_codec = _Codec(1, 1, _write_catalog_detail_reply, _read_catalog_detail_reply)
"""Wire codec for ``CatalogDetailReply`` (1 data words, 1 pointers)."""


def _write_list_series_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["storeSeriesId"])
    if v.get("name") is not None:
        s.set_text(1, v["name"])
    s.set_text(2, v["region"])
    s.set_u32(0, v["page"])
    s.set_u32(1, v["limit"])


def _read_list_series_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "storeSeriesId": s.get_text(0),
        "region": s.get_text(2),
        "page": s.get_u32(0),
        "limit": s.get_u32(1),
    }
    name = s.get_text(1)
    if not (name == ""):
        out["name"] = name
    return out


_list_series_params_codec = _Codec(1, 3, _write_list_series_params, _read_list_series_params)
"""Wire codec for ``ListSeriesParams`` (1 data words, 3 pointers)."""


def _write_list_contributor_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["storeContributorId"])
    if v.get("name") is not None:
        s.set_text(1, v["name"])
    s.set_u16(0, _ord(A.CREDIT_ROLES, v["role"], "CreditRole"))
    s.set_text(2, v["region"])
    s.set_u32(1, v["page"])
    s.set_u32(2, v["limit"])


def _read_list_contributor_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "storeContributorId": s.get_text(0),
        "role": _from_ord(A.CREDIT_ROLES, s.get_u16(0), "CreditRole"),
        "region": s.get_text(2),
        "page": s.get_u32(1),
        "limit": s.get_u32(2),
    }
    name = s.get_text(1)
    if not (name == ""):
        out["name"] = name
    return out


_list_contributor_params_codec = _Codec(2, 3, _write_list_contributor_params, _read_list_contributor_params)
"""Wire codec for ``ListContributorParams`` (2 data words, 3 pointers)."""


def _write_entity_profile(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("name") is not None:
        s.set_text(0, v["name"])
    if v.get("description") is not None:
        s.set_text(1, v["description"])
    if v.get("imageUrl") is not None:
        s.set_text(2, v["imageUrl"])
    if v.get("url") is not None:
        s.set_text(3, v["url"])


def _read_entity_profile(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    name = s.get_text(0)
    if not (name == ""):
        out["name"] = name
    description = s.get_text(1)
    if not (description == ""):
        out["description"] = description
    image_url = s.get_text(2)
    if not (image_url == ""):
        out["imageUrl"] = image_url
    url = s.get_text(3)
    if not (url == ""):
        out["url"] = url
    return out


_entity_profile_codec = _Codec(0, 4, _write_entity_profile, _read_entity_profile)
"""Wire codec for ``EntityProfile`` (0 data words, 4 pointers)."""


def _write_entity_listing(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["found"])
    if v.get("profile") is not None:
        _entity_profile_codec.write(s.init_struct(0, 0, 4), v["profile"], caps)
    items = s.init_struct_list(1, len(v["hits"]), 9, 21)
    for item, elem in zip(items, v["hits"], strict=True):
        _catalog_hit_codec.write(item, elem, caps)
    if v.get("nextPage") is not None:
        s.set_u32(1, v["nextPage"])
    if v.get("total") is not None:
        s.set_u32(2, v["total"])


def _read_entity_listing(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "found": s.get_bool(0),
        "profile": _entity_profile_codec.read(s.get_struct(0, 0, 4), caps),
        "hits": [_catalog_hit_codec.read(item, caps) for item in s.get_struct_list(1, 9, 21)],
    }
    next_page = s.get_u32(1)
    if not (next_page == 0):
        out["nextPage"] = next_page
    total = s.get_u32(2)
    if not (total == 0):
        out["total"] = total
    return out


_entity_listing_codec = _Codec(2, 2, _write_entity_listing, _read_entity_listing)
"""Wire codec for ``EntityListing`` (2 data words, 2 pointers)."""


def _write_entity_listing_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _entity_listing_codec.write(s.init_struct(0, 2, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown EntityListingReply union member: {kind}")


def _read_entity_listing_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _entity_listing_codec.read(s.get_struct(0, 2, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown EntityListingReply union member: {disc}")


_entity_listing_reply_codec = _Codec(1, 1, _write_entity_listing_reply, _read_entity_listing_reply)
"""Wire codec for ``EntityListingReply`` (1 data words, 1 pointers)."""


def _write_feed_attribution(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["label"])
    if v.get("url") is not None:
        s.set_text(1, v["url"])


def _read_feed_attribution(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "label": s.get_text(0),
    }
    url = s.get_text(1)
    if not (url == ""):
        out["url"] = url
    return out


_feed_attribution_codec = _Codec(0, 2, _write_feed_attribution, _read_feed_attribution)
"""Wire codec for ``FeedAttribution`` (0 data words, 2 pointers)."""


def _write_feed_descriptor(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["feedId"])
    s.set_text(1, v["title"])
    if v.get("subtitle") is not None:
        s.set_text(2, v["subtitle"])
    s.set_u16(0, _ord(A.FEED_KINDS, v["kind"], "FeedKind"))
    s.set_text_list(3, v["regions"])
    s.set_text_list(4, v["languages"])
    if v.get("refreshEveryHours") is not None:
        s.set_u32(1, v["refreshEveryHours"])
    if v.get("attribution") is not None:
        _feed_attribution_codec.write(s.init_struct(5, 0, 2), v["attribution"], caps)
    s.set_u16_list(6, [_ord(A.MEDIA_KINDS, v, "MediaKind") for v in v["mediaKinds"]])


def _read_feed_descriptor(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "feedId": s.get_text(0),
        "title": s.get_text(1),
        "kind": _from_ord(A.FEED_KINDS, s.get_u16(0), "FeedKind"),
        "regions": s.get_text_list(3),
        "languages": s.get_text_list(4),
        "attribution": _feed_attribution_codec.read(s.get_struct(5, 0, 2), caps),
        "mediaKinds": [_from_ord(A.MEDIA_KINDS, v, "MediaKind") for v in s.get_u16_list(6)],
    }
    subtitle = s.get_text(2)
    if not (subtitle == ""):
        out["subtitle"] = subtitle
    refresh_every_hours = s.get_u32(1)
    if not (refresh_every_hours == 0):
        out["refreshEveryHours"] = refresh_every_hours
    return out


_feed_descriptor_codec = _Codec(1, 7, _write_feed_descriptor, _read_feed_descriptor)
"""Wire codec for ``FeedDescriptor`` (1 data words, 7 pointers)."""


def _write_feed_list(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["feeds"]), 1, 7)
    for item, elem in zip(items, v["feeds"], strict=True):
        _feed_descriptor_codec.write(item, elem, caps)


def _read_feed_list(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "feeds": [_feed_descriptor_codec.read(item, caps) for item in s.get_struct_list(0, 1, 7)],
    }


_feed_list_codec = _Codec(0, 1, _write_feed_list, _read_feed_list)
"""Wire codec for ``FeedList`` (0 data words, 1 pointers)."""


def _write_feed_list_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _feed_list_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown FeedListReply union member: {kind}")


def _read_feed_list_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _feed_list_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown FeedListReply union member: {disc}")


_feed_list_reply_codec = _Codec(1, 1, _write_feed_list_reply, _read_feed_list_reply)
"""Wire codec for ``FeedListReply`` (1 data words, 1 pointers)."""


def _write_read_feed_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["feedId"])
    s.set_text(1, v["region"])
    s.set_text(2, v["cursor"])
    s.set_u32(0, v["limit"])


def _read_read_feed_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "feedId": s.get_text(0),
        "region": s.get_text(1),
        "cursor": s.get_text(2),
        "limit": s.get_u32(0),
    }


_read_feed_params_codec = _Codec(1, 3, _write_read_feed_params, _read_read_feed_params)
"""Wire codec for ``ReadFeedParams`` (1 data words, 3 pointers)."""


def _write_feed_entry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["rank"])
    if v.get("previousRank") is not None:
        s.set_u32(1, v["previousRank"])
    if v.get("weeksOnList") is not None:
        s.set_u32(2, v["weeksOnList"])
    if v.get("hit") is not None:
        _catalog_hit_codec.write(s.init_struct(0, 9, 21), v["hit"], caps)


def _read_feed_entry(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "rank": s.get_u32(0),
        "hit": _catalog_hit_codec.read(s.get_struct(0, 9, 21), caps),
    }
    previous_rank = s.get_u32(1)
    if not (previous_rank == 0):
        out["previousRank"] = previous_rank
    weeks_on_list = s.get_u32(2)
    if not (weeks_on_list == 0):
        out["weeksOnList"] = weeks_on_list
    return out


_feed_entry_codec = _Codec(2, 1, _write_feed_entry, _read_feed_entry)
"""Wire codec for ``FeedEntry`` (2 data words, 1 pointers)."""


def _write_feed_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("listDate") is not None:
        s.set_text(0, v["listDate"])
    items = s.init_struct_list(1, len(v["entries"]), 2, 1)
    for item, elem in zip(items, v["entries"], strict=True):
        _feed_entry_codec.write(item, elem, caps)
    if v.get("nextCursor") is not None:
        s.set_text(2, v["nextCursor"])


def _read_feed_page(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "entries": [_feed_entry_codec.read(item, caps) for item in s.get_struct_list(1, 2, 1)],
    }
    list_date = s.get_text(0)
    if not (list_date == ""):
        out["listDate"] = list_date
    next_cursor = s.get_text(2)
    if not (next_cursor == ""):
        out["nextCursor"] = next_cursor
    return out


_feed_page_codec = _Codec(0, 3, _write_feed_page, _read_feed_page)
"""Wire codec for ``FeedPage`` (0 data words, 3 pointers)."""


def _write_feed_page_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _feed_page_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown FeedPageReply union member: {kind}")


def _read_feed_page_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _feed_page_codec.read(s.get_struct(0, 0, 3), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown FeedPageReply union member: {disc}")


_feed_page_reply_codec = _Codec(1, 1, _write_feed_page_reply, _read_feed_page_reply)
"""Wire codec for ``FeedPageReply`` (1 data words, 1 pointers)."""


def _write_purchase_hint(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["productId"])
    if v.get("title") is not None:
        s.set_text(1, v["title"])
    if v.get("url") is not None:
        s.set_text(2, v["url"])
    if v.get("priceCents") is not None:
        s.set_i64(0, v["priceCents"])
    if v.get("currency") is not None:
        s.set_text(3, v["currency"])
    if v.get("priceLabel") is not None:
        s.set_text(4, v["priceLabel"])
    if v.get("listPriceCents") is not None:
        s.set_i64(1, v["listPriceCents"])
    if v.get("listPriceLabel") is not None:
        s.set_text(5, v["listPriceLabel"])
    if v.get("memberPriceCents") is not None:
        s.set_i64(2, v["memberPriceCents"])
    if v.get("memberPriceLabel") is not None:
        s.set_text(6, v["memberPriceLabel"])
    if v.get("regularPriceCents") is not None:
        s.set_i64(3, v["regularPriceCents"])
    if v.get("regularPriceLabel") is not None:
        s.set_text(7, v["regularPriceLabel"])
    if v.get("saleEndsAt") is not None:
        s.set_text(8, v["saleEndsAt"])
    if v.get("creditPrice") is not None:
        s.set_i64(4, v["creditPrice"])
    if v.get("creditSale") is not None:
        s.set_u16(20, _ord(A.CREDIT_SALES, v["creditSale"], "CreditSale"))


def _read_purchase_hint(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "productId": s.get_text(0),
    }
    title = s.get_text(1)
    if not (title == ""):
        out["title"] = title
    url = s.get_text(2)
    if not (url == ""):
        out["url"] = url
    price_cents = s.get_i64(0)
    if not (price_cents == 0):
        out["priceCents"] = price_cents
    currency = s.get_text(3)
    if not (currency == ""):
        out["currency"] = currency
    price_label = s.get_text(4)
    if not (price_label == ""):
        out["priceLabel"] = price_label
    list_price_cents = s.get_i64(1)
    if not (list_price_cents == 0):
        out["listPriceCents"] = list_price_cents
    list_price_label = s.get_text(5)
    if not (list_price_label == ""):
        out["listPriceLabel"] = list_price_label
    member_price_cents = s.get_i64(2)
    if not (member_price_cents == 0):
        out["memberPriceCents"] = member_price_cents
    member_price_label = s.get_text(6)
    if not (member_price_label == ""):
        out["memberPriceLabel"] = member_price_label
    regular_price_cents = s.get_i64(3)
    if not (regular_price_cents == 0):
        out["regularPriceCents"] = regular_price_cents
    regular_price_label = s.get_text(7)
    if not (regular_price_label == ""):
        out["regularPriceLabel"] = regular_price_label
    sale_ends_at = s.get_text(8)
    if not (sale_ends_at == ""):
        out["saleEndsAt"] = sale_ends_at
    credit_price = s.get_i64(4)
    if not (credit_price == 0):
        out["creditPrice"] = credit_price
    credit_sale = _from_ord(A.CREDIT_SALES, s.get_u16(20), "CreditSale")
    if not (credit_sale == "unknown"):
        out["creditSale"] = credit_sale
    return out


_purchase_hint_codec = _Codec(6, 9, _write_purchase_hint, _read_purchase_hint)
"""Wire codec for ``PurchaseHint`` (6 data words, 9 pointers)."""


def _write_purchase_hint_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["found"])
    if v.get("hint") is not None:
        _purchase_hint_codec.write(s.init_struct(0, 6, 9), v["hint"], caps)
    items = s.init_struct_list(1, len(v["records"]), 0, 2)
    for item, elem in zip(items, v["records"], strict=True):
        _priced_record_codec.write(item, elem, caps)
    s.set_bool(1, v["incomplete"])


def _read_purchase_hint_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "found": s.get_bool(0),
        "hint": _purchase_hint_codec.read(s.get_struct(0, 6, 9), caps),
        "records": [_priced_record_codec.read(item, caps) for item in s.get_struct_list(1, 0, 2)],
        "incomplete": s.get_bool(1),
    }


_purchase_hint_result_codec = _Codec(1, 2, _write_purchase_hint_result, _read_purchase_hint_result)
"""Wire codec for ``PurchaseHintResult`` (1 data words, 2 pointers)."""


def _write_priced_record(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("record") is not None:
        _catalog_hit_codec.write(s.init_struct(0, 9, 21), v["record"], caps)
    if v.get("hint") is not None:
        _purchase_hint_codec.write(s.init_struct(1, 6, 9), v["hint"], caps)


def _read_priced_record(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "record": _catalog_hit_codec.read(s.get_struct(0, 9, 21), caps),
        "hint": _purchase_hint_codec.read(s.get_struct(1, 6, 9), caps),
    }


_priced_record_codec = _Codec(0, 2, _write_priced_record, _read_priced_record)
"""Wire codec for ``PricedRecord`` (0 data words, 2 pointers)."""


def _write_purchase_hint_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _purchase_hint_result_codec.write(s.init_struct(0, 1, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown PurchaseHintReply union member: {kind}")


def _read_purchase_hint_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _purchase_hint_result_codec.read(s.get_struct(0, 1, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown PurchaseHintReply union member: {disc}")


_purchase_hint_reply_codec = _Codec(1, 1, _write_purchase_hint_reply, _read_purchase_hint_reply)
"""Wire codec for ``PurchaseHintReply`` (1 data words, 1 pointers)."""


def _write_purchase_hints_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["queries"]), 1, 6)
    for item, elem in zip(items, v["queries"], strict=True):
        _purchase_hint_params_codec.write(item, elem, caps)


def _read_purchase_hints_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "queries": [_purchase_hint_params_codec.read(item, caps) for item in s.get_struct_list(0, 1, 6)],
    }


_purchase_hints_params_codec = _Codec(0, 1, _write_purchase_hints_params, _read_purchase_hints_params)
"""Wire codec for ``PurchaseHintsParams`` (0 data words, 1 pointers)."""


def _write_purchase_hints_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["results"]), 1, 2)
    for item, elem in zip(items, v["results"], strict=True):
        _purchase_hint_result_codec.write(item, elem, caps)


def _read_purchase_hints_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "results": [_purchase_hint_result_codec.read(item, caps) for item in s.get_struct_list(0, 1, 2)],
    }


_purchase_hints_result_codec = _Codec(0, 1, _write_purchase_hints_result, _read_purchase_hints_result)
"""Wire codec for ``PurchaseHintsResult`` (0 data words, 1 pointers)."""


def _write_purchase_hints_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _purchase_hints_result_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown PurchaseHintsReply union member: {kind}")


def _read_purchase_hints_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _purchase_hints_result_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown PurchaseHintsReply union member: {disc}")


_purchase_hints_reply_codec = _Codec(1, 1, _write_purchase_hints_reply, _read_purchase_hints_reply)
"""Wire codec for ``PurchaseHintsReply`` (1 data words, 1 pointers)."""


def _write_quality_offer(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.OFFERED_CODECS, v["codec"], "OfferedCodec"))
    s.set_u16(1, _ord(A.OFFERED_AAC_PROFILES, v["aacProfile"], "OfferedAacProfile"))
    if v.get("bitrateKbps") is not None:
        s.set_u32(1, v["bitrateKbps"])
    if v.get("sampleRateHz") is not None:
        s.set_u32(2, v["sampleRateHz"])
    if v.get("channels") is not None:
        s.set_u32(3, v["channels"])


def _read_quality_offer(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "codec": _from_ord(A.OFFERED_CODECS, s.get_u16(0), "OfferedCodec"),
        "aacProfile": _from_ord(A.OFFERED_AAC_PROFILES, s.get_u16(1), "OfferedAacProfile"),
    }
    bitrate_kbps = s.get_u32(1)
    if not (bitrate_kbps == 0):
        out["bitrateKbps"] = bitrate_kbps
    sample_rate_hz = s.get_u32(2)
    if not (sample_rate_hz == 0):
        out["sampleRateHz"] = sample_rate_hz
    channels = s.get_u32(3)
    if not (channels == 0):
        out["channels"] = channels
    return out


_quality_offer_codec = _Codec(2, 0, _write_quality_offer, _read_quality_offer)
"""Wire codec for ``QualityOffer`` (2 data words, 0 pointers)."""


def _write_quality_offers_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["accountId"])
    if v.get("credentials") is not None:
        s.set_data(1, v["credentials"])
    if v.get("sourceConfig") is not None:
        _extensible_config_codec.write(s.init_struct(2, 1, 2), v["sourceConfig"], caps)
    s.set_text_list(3, v["titleIds"])
    if v.get("fetch") is not None:
        _fetch_options_codec.write(s.init_struct(4, 1, 2), v["fetch"], caps)
    s.set_bool(0, v["refreshKeptElsewhere"])


def _read_quality_offers_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "accountId": s.get_text(0),
        "sourceConfig": _extensible_config_codec.read(s.get_struct(2, 1, 2), caps),
        "titleIds": s.get_text_list(3),
        "fetch": _fetch_options_codec.read(s.get_struct(4, 1, 2), caps),
        "refreshKeptElsewhere": s.get_bool(0),
    }
    credentials = s.get_data(1)
    if not (len(credentials) == 0):
        out["credentials"] = credentials
    return out


_quality_offers_params_codec = _Codec(1, 5, _write_quality_offers_params, _read_quality_offers_params)
"""Wire codec for ``QualityOffersParams`` (1 data words, 5 pointers)."""


def _write_title_quality_offer(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["found"])
    if v.get("offer") is not None:
        _quality_offer_codec.write(s.init_struct(0, 2, 0), v["offer"], caps)


def _read_title_quality_offer(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "found": s.get_bool(0),
        "offer": _quality_offer_codec.read(s.get_struct(0, 2, 0), caps),
    }


_title_quality_offer_codec = _Codec(1, 1, _write_title_quality_offer, _read_title_quality_offer)
"""Wire codec for ``TitleQualityOffer`` (1 data words, 1 pointers)."""


def _write_quality_offers_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["offers"]), 1, 1)
    for item, elem in zip(items, v["offers"], strict=True):
        _title_quality_offer_codec.write(item, elem, caps)
    if v.get("refreshedCredentials") is not None:
        s.set_data(1, v["refreshedCredentials"])


def _read_quality_offers_result(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "offers": [_title_quality_offer_codec.read(item, caps) for item in s.get_struct_list(0, 1, 1)],
    }
    refreshed_credentials = s.get_data(1)
    if not (len(refreshed_credentials) == 0):
        out["refreshedCredentials"] = refreshed_credentials
    return out


_quality_offers_result_codec = _Codec(0, 2, _write_quality_offers_result, _read_quality_offers_result)
"""Wire codec for ``QualityOffersResult`` (0 data words, 2 pointers)."""


def _write_quality_offers_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _quality_offers_result_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown QualityOffersReply union member: {kind}")


def _read_quality_offers_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _quality_offers_result_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown QualityOffersReply union member: {disc}")


_quality_offers_reply_codec = _Codec(1, 1, _write_quality_offers_reply, _read_quality_offers_reply)
"""Wire codec for ``QualityOffersReply`` (1 data words, 1 pointers)."""


def _write_scan_library_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["force"])


def _read_scan_library_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "force": s.get_bool(0),
    }


_scan_library_params_codec = _Codec(1, 0, _write_scan_library_params, _read_scan_library_params)
"""Wire codec for ``ScanLibraryParams`` (1 data words, 0 pointers)."""


def _write_authenticate_user_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["username"])
    s.set_text(1, v["password"])


def _read_authenticate_user_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "username": s.get_text(0),
        "password": s.get_text(1),
    }


_authenticate_user_params_codec = _Codec(0, 2, _write_authenticate_user_params, _read_authenticate_user_params)
"""Wire codec for ``AuthenticateUserParams`` (0 data words, 2 pointers)."""


def _write_external_user(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["provider"])
    s.set_text(1, v["externalUserId"])
    if v.get("displayName") is not None:
        s.set_text(2, v["displayName"])
    if v.get("accessToken") is not None:
        s.set_text(3, v["accessToken"])


def _read_external_user(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "provider": s.get_text(0),
        "externalUserId": s.get_text(1),
    }
    display_name = s.get_text(2)
    if not (display_name == ""):
        out["displayName"] = display_name
    access_token = s.get_text(3)
    if not (access_token == ""):
        out["accessToken"] = access_token
    return out


_external_user_codec = _Codec(0, 4, _write_external_user, _read_external_user)
"""Wire codec for ``ExternalUser`` (0 data words, 4 pointers)."""


def _write_external_user_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _external_user_codec.write(s.init_struct(0, 0, 4), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ExternalUserReply union member: {kind}")


def _read_external_user_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _external_user_codec.read(s.get_struct(0, 0, 4), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ExternalUserReply union member: {disc}")


_external_user_reply_codec = _Codec(1, 1, _write_external_user_reply, _read_external_user_reply)
"""Wire codec for ``ExternalUserReply`` (1 data words, 1 pointers)."""


def _write_event_poll_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["users"]), 0, 4)
    for item, elem in zip(items, v["users"], strict=True):
        _external_user_codec.write(item, elem, caps)


def _read_event_poll_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "users": [_external_user_codec.read(item, caps) for item in s.get_struct_list(0, 0, 4)],
    }


_event_poll_result_codec = _Codec(0, 1, _write_event_poll_result, _read_event_poll_result)
"""Wire codec for ``EventPollResult`` (0 data words, 1 pointers)."""


def _write_event_poll_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _event_poll_result_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown EventPollReply union member: {kind}")


def _read_event_poll_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _event_poll_result_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown EventPollReply union member: {disc}")


_event_poll_reply_codec = _Codec(1, 1, _write_event_poll_reply, _read_event_poll_reply)
"""Wire codec for ``EventPollReply`` (1 data words, 1 pointers)."""


def _write_listening_progress(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["externalUserId"])
    s.set_text(1, v["externalItemId"])
    if v.get("identityId") is not None:
        s.set_i64(0, v["identityId"])
    if v.get("title") is not None:
        s.set_text(2, v["title"])
    if v.get("authors") is not None:
        s.set_text(3, v["authors"])
    if v.get("asin") is not None:
        s.set_text(4, v["asin"])
    if v.get("isbn") is not None:
        s.set_text(5, v["isbn"])
    if v.get("progress") is not None:
        s.set_f64(1, v["progress"])
    if v.get("currentTimeSeconds") is not None:
        s.set_f64(2, v["currentTimeSeconds"])
    if v.get("durationSeconds") is not None:
        s.set_f64(3, v["durationSeconds"])
    s.set_bool(256, v["isFinished"])
    if v.get("lastListenedAtUnixMs") is not None:
        s.set_u64(5, v["lastListenedAtUnixMs"])


def _read_listening_progress(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "externalUserId": s.get_text(0),
        "externalItemId": s.get_text(1),
        "isFinished": s.get_bool(256),
    }
    identity_id = s.get_i64(0)
    if not (identity_id == 0):
        out["identityId"] = identity_id
    title = s.get_text(2)
    if not (title == ""):
        out["title"] = title
    authors = s.get_text(3)
    if not (authors == ""):
        out["authors"] = authors
    asin = s.get_text(4)
    if not (asin == ""):
        out["asin"] = asin
    isbn = s.get_text(5)
    if not (isbn == ""):
        out["isbn"] = isbn
    progress = s.get_f64(1)
    if not (progress == 0):
        out["progress"] = progress
    current_time_seconds = s.get_f64(2)
    if not (current_time_seconds == 0):
        out["currentTimeSeconds"] = current_time_seconds
    duration_seconds = s.get_f64(3)
    if not (duration_seconds == 0):
        out["durationSeconds"] = duration_seconds
    last_listened_at_unix_ms = s.get_u64(5)
    if not (last_listened_at_unix_ms == 0):
        out["lastListenedAtUnixMs"] = last_listened_at_unix_ms
    return out


_listening_progress_codec = _Codec(6, 6, _write_listening_progress, _read_listening_progress)
"""Wire codec for ``ListeningProgress`` (6 data words, 6 pointers)."""


def _write_sync_listening_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["items"]), 6, 6)
    for item, elem in zip(items, v["items"], strict=True):
        _listening_progress_codec.write(item, elem, caps)


def _read_sync_listening_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "items": [_listening_progress_codec.read(item, caps) for item in s.get_struct_list(0, 6, 6)],
    }


_sync_listening_result_codec = _Codec(0, 1, _write_sync_listening_result, _read_sync_listening_result)
"""Wire codec for ``SyncListeningResult`` (0 data words, 1 pointers)."""


def _write_sync_listening_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _sync_listening_result_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown SyncListeningReply union member: {kind}")


def _read_sync_listening_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _sync_listening_result_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown SyncListeningReply union member: {disc}")


_sync_listening_reply_codec = _Codec(1, 1, _write_sync_listening_reply, _read_sync_listening_reply)
"""Wire codec for ``SyncListeningReply`` (1 data words, 1 pointers)."""


def _write_plugin_event(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["eventType"])
    s.set_u32(0, v["schemaVersion"])
    s.set_text(1, v["deduplicationKey"])
    s.set_data(2, v["payload"])
    s.set_u64(1, v["occurredAtUnixMs"])
    s.set_text(3, v["correlationId"])
    s.set_text(4, v["causationId"])


def _read_plugin_event(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "eventType": s.get_text(0),
        "schemaVersion": s.get_u32(0),
        "deduplicationKey": s.get_text(1),
        "payload": s.get_data(2),
        "occurredAtUnixMs": s.get_u64(1),
        "correlationId": s.get_text(3),
        "causationId": s.get_text(4),
    }


_plugin_event_codec = _Codec(2, 5, _write_plugin_event, _read_plugin_event)
"""Wire codec for ``PluginEvent`` (2 data words, 5 pointers)."""


def _write_publish_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["eventId"])
    s.set_bool(0, v["duplicate"])


def _read_publish_ok(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "eventId": s.get_text(0),
        "duplicate": s.get_bool(0),
    }


_publish_ok_codec = _Codec(1, 1, _write_publish_ok, _read_publish_ok)
"""Wire codec for ``PublishOk`` (1 data words, 1 pointers)."""


def _write_publish_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _publish_ok_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown PublishReply union member: {kind}")


def _read_publish_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _publish_ok_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown PublishReply union member: {disc}")


_publish_reply_codec = _Codec(1, 1, _write_publish_reply, _read_publish_reply)
"""Wire codec for ``PublishReply`` (1 data words, 1 pointers)."""


def _write_invocation(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["id"])
    s.set_text(1, v["accountId"])
    s.set_u64(0, v["deadlineUnixMs"])
    s.set_text(2, v["correlationId"])
    s.set_text(3, v["causationId"])
    s.set_u16(4, _ord(A.INVOCATION_PURPOSES, v["purpose"], "InvocationPurpose"))


def _read_invocation(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "id": s.get_text(0),
        "accountId": s.get_text(1),
        "deadlineUnixMs": s.get_u64(0),
        "correlationId": s.get_text(2),
        "causationId": s.get_text(3),
        "purpose": _from_ord(A.INVOCATION_PURPOSES, s.get_u16(4), "InvocationPurpose"),
    }


_invocation_codec = _Codec(2, 4, _write_invocation, _read_invocation)
"""Wire codec for ``Invocation`` (2 data words, 4 pointers)."""


def _write_queue_message(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["id"])
    s.set_u64(0, v["timestampUnixMs"])
    s.set_data(1, v["body"])
    s.set_text(2, v["contentType"])
    s.set_u32(2, v["attempts"])
    s.set_text(3, v["source"])


def _read_queue_message(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "id": s.get_text(0),
        "timestampUnixMs": s.get_u64(0),
        "body": s.get_data(1),
        "contentType": s.get_text(2),
        "attempts": s.get_u32(2),
        "source": s.get_text(3),
    }


_queue_message_codec = _Codec(2, 4, _write_queue_message, _read_queue_message)
"""Wire codec for ``QueueMessage`` (2 data words, 4 pointers)."""


def _write_queue_batch(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["queue"])
    items = s.init_struct_list(1, len(v["messages"]), 2, 4)
    for item, elem in zip(items, v["messages"], strict=True):
        _queue_message_codec.write(item, elem, caps)


def _read_queue_batch(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "queue": s.get_text(0),
        "messages": [_queue_message_codec.read(item, caps) for item in s.get_struct_list(1, 2, 4)],
    }


_queue_batch_codec = _Codec(0, 2, _write_queue_batch, _read_queue_batch)
"""Wire codec for ``QueueBatch`` (0 data words, 2 pointers)."""


def _write_queue_retry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["delaySeconds"])
    s.set_text(0, v["reason"])


def _read_queue_retry(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "delaySeconds": s.get_u32(0),
        "reason": s.get_text(0),
    }


_queue_retry_codec = _Codec(1, 1, _write_queue_retry, _read_queue_retry)
"""Wire codec for ``QueueRetry`` (1 data words, 1 pointers)."""


def _write_queue_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ack":
        s.set_u16(0, 0)
    elif kind == "retry":
        s.set_u16(0, 1)
        _queue_retry_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    else:
        raise ValueError(f"unknown QueueResult union member: {kind}")


def _read_queue_result(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ack"}
    elif disc == 1:
        return {"kind": "retry", "value": _queue_retry_codec.read(s.get_struct(0, 1, 1), caps)}
    raise ValueError(f"unknown QueueResult union member: {disc}")


_queue_result_codec = _Codec(1, 1, _write_queue_result, _read_queue_result)
"""Wire codec for ``QueueResult`` (1 data words, 1 pointers)."""


def _write_queue_batch_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["results"]), 1, 1)
    for item, elem in zip(items, v["results"], strict=True):
        _queue_result_codec.write(item, elem, caps)


def _read_queue_batch_ok(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "results": [_queue_result_codec.read(item, caps) for item in s.get_struct_list(0, 1, 1)],
    }


_queue_batch_ok_codec = _Codec(0, 1, _write_queue_batch_ok, _read_queue_batch_ok)
"""Wire codec for ``QueueBatchOk`` (0 data words, 1 pointers)."""


def _write_queue_batch_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _queue_batch_ok_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown QueueBatchReply union member: {kind}")


def _read_queue_batch_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _queue_batch_ok_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown QueueBatchReply union member: {disc}")


_queue_batch_reply_codec = _Codec(1, 1, _write_queue_batch_reply, _read_queue_batch_reply)
"""Wire codec for ``QueueBatchReply`` (1 data words, 1 pointers)."""


def _write_queue_send_message(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_data(0, v["body"])
    s.set_text(1, v["contentType"])
    s.set_u32(0, v["delaySeconds"])


def _read_queue_send_message(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "body": s.get_data(0),
        "contentType": s.get_text(1),
        "delaySeconds": s.get_u32(0),
    }


_queue_send_message_codec = _Codec(1, 2, _write_queue_send_message, _read_queue_send_message)
"""Wire codec for ``QueueSendMessage`` (1 data words, 2 pointers)."""


def _write_queue_send_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["messageIds"])


def _read_queue_send_ok(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "messageIds": s.get_text_list(0),
    }


_queue_send_ok_codec = _Codec(0, 1, _write_queue_send_ok, _read_queue_send_ok)
"""Wire codec for ``QueueSendOk`` (0 data words, 1 pointers)."""


def _write_queue_send_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _queue_send_ok_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown QueueSendReply union member: {kind}")


def _read_queue_send_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _queue_send_ok_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown QueueSendReply union member: {disc}")


_queue_send_reply_codec = _Codec(1, 1, _write_queue_send_reply, _read_queue_send_reply)
"""Wire codec for ``QueueSendReply`` (1 data words, 1 pointers)."""


def _write_kv_put_options(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u64(0, v["expirationUnixMs"])
    s.set_u64(1, v["expirationTtlSeconds"])
    s.set_text(0, v["metadata"])


def _read_kv_put_options(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "expirationUnixMs": s.get_u64(0),
        "expirationTtlSeconds": s.get_u64(1),
        "metadata": s.get_text(0),
    }


_kv_put_options_codec = _Codec(2, 1, _write_kv_put_options, _read_kv_put_options)
"""Wire codec for ``KvPutOptions`` (2 data words, 1 pointers)."""


def _write_kv_get_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["found"])
    s.set_data(0, v["value"])
    s.set_text(1, v["metadata"])
    s.set_u64(1, v["expirationUnixMs"])


def _read_kv_get_ok(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "found": s.get_bool(0),
        "value": s.get_data(0),
        "metadata": s.get_text(1),
        "expirationUnixMs": s.get_u64(1),
    }


_kv_get_ok_codec = _Codec(2, 2, _write_kv_get_ok, _read_kv_get_ok)
"""Wire codec for ``KvGetOk`` (2 data words, 2 pointers)."""


def _write_kv_get_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _kv_get_ok_codec.write(s.init_struct(0, 2, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown KvGetReply union member: {kind}")


def _read_kv_get_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _kv_get_ok_codec.read(s.get_struct(0, 2, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown KvGetReply union member: {disc}")


_kv_get_reply_codec = _Codec(1, 1, _write_kv_get_reply, _read_kv_get_reply)
"""Wire codec for ``KvGetReply`` (1 data words, 1 pointers)."""


def _write_kv_put_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u64(0, v["expirationUnixMs"])


def _read_kv_put_ok(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "expirationUnixMs": s.get_u64(0),
    }


_kv_put_ok_codec = _Codec(1, 0, _write_kv_put_ok, _read_kv_put_ok)
"""Wire codec for ``KvPutOk`` (1 data words, 0 pointers)."""


def _write_kv_delete_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["existed"])


def _read_kv_delete_ok(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "existed": s.get_bool(0),
    }


_kv_delete_ok_codec = _Codec(1, 0, _write_kv_delete_ok, _read_kv_delete_ok)
"""Wire codec for ``KvDeleteOk`` (1 data words, 0 pointers)."""


def _write_kv_put_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _kv_put_ok_codec.write(s.init_struct(0, 1, 0), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown KvPutReply union member: {kind}")


def _read_kv_put_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _kv_put_ok_codec.read(s.get_struct(0, 1, 0), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown KvPutReply union member: {disc}")


_kv_put_reply_codec = _Codec(1, 1, _write_kv_put_reply, _read_kv_put_reply)
"""Wire codec for ``KvPutReply`` (1 data words, 1 pointers)."""


def _write_kv_delete_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _kv_delete_ok_codec.write(s.init_struct(0, 1, 0), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown KvDeleteReply union member: {kind}")


def _read_kv_delete_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _kv_delete_ok_codec.read(s.get_struct(0, 1, 0), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown KvDeleteReply union member: {disc}")


_kv_delete_reply_codec = _Codec(1, 1, _write_kv_delete_reply, _read_kv_delete_reply)
"""Wire codec for ``KvDeleteReply`` (1 data words, 1 pointers)."""


def _write_kv_list_options(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["prefix"])
    s.set_text(1, v["cursor"])
    s.set_u32(0, v["limit"])


def _read_kv_list_options(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "prefix": s.get_text(0),
        "cursor": s.get_text(1),
        "limit": s.get_u32(0),
    }


_kv_list_options_codec = _Codec(1, 2, _write_kv_list_options, _read_kv_list_options)
"""Wire codec for ``KvListOptions`` (1 data words, 2 pointers)."""


def _write_kv_list_key(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_text(1, v["metadata"])
    s.set_u64(0, v["expirationUnixMs"])


def _read_kv_list_key(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "metadata": s.get_text(1),
        "expirationUnixMs": s.get_u64(0),
    }


_kv_list_key_codec = _Codec(1, 2, _write_kv_list_key, _read_kv_list_key)
"""Wire codec for ``KvListKey`` (1 data words, 2 pointers)."""


def _write_kv_list_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["keys"]), 1, 2)
    for item, elem in zip(items, v["keys"], strict=True):
        _kv_list_key_codec.write(item, elem, caps)
    s.set_bool(0, v["listComplete"])
    s.set_text(1, v["cursor"])


def _read_kv_list_ok(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "keys": [_kv_list_key_codec.read(item, caps) for item in s.get_struct_list(0, 1, 2)],
        "listComplete": s.get_bool(0),
        "cursor": s.get_text(1),
    }


_kv_list_ok_codec = _Codec(1, 2, _write_kv_list_ok, _read_kv_list_ok)
"""Wire codec for ``KvListOk`` (1 data words, 2 pointers)."""


def _write_kv_list_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _kv_list_ok_codec.write(s.init_struct(0, 1, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown KvListReply union member: {kind}")


def _read_kv_list_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _kv_list_ok_codec.read(s.get_struct(0, 1, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown KvListReply union member: {disc}")


_kv_list_reply_codec = _Codec(1, 1, _write_kv_list_reply, _read_kv_list_reply)
"""Wire codec for ``KvListReply`` (1 data words, 1 pointers)."""


def _write_scheduled_controller(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["cron"])
    s.set_u64(0, v["scheduledTime"])
    s.set_text(1, v["fireId"])
    s.set_u32(2, v["attempt"])
    s.set_u64(2, v["deadlineUnixMs"])


def _read_scheduled_controller(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "cron": s.get_text(0),
        "scheduledTime": s.get_u64(0),
        "fireId": s.get_text(1),
        "attempt": s.get_u32(2),
        "deadlineUnixMs": s.get_u64(2),
    }


_scheduled_controller_codec = _Codec(3, 2, _write_scheduled_controller, _read_scheduled_controller)
"""Wire codec for ``ScheduledController`` (3 data words, 2 pointers)."""


def _write_metadata_lookup_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["identifiers"]), 1, 2)
    for item, elem in zip(items, v["identifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    if v.get("marketplace") is not None:
        s.set_text(1, v["marketplace"])
    if v.get("limit") is not None:
        s.set_u32(0, v["limit"])
    if v.get("credential") is not None:
        _account_credential_codec.write(s.init_struct(2, 1, 2), v["credential"], caps)


def _read_metadata_lookup_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "identifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(0, 1, 2)],
        "credential": _account_credential_codec.read(s.get_struct(2, 1, 2), caps),
    }
    marketplace = s.get_text(1)
    if not (marketplace == ""):
        out["marketplace"] = marketplace
    limit = s.get_u32(0)
    if not (limit == 0):
        out["limit"] = limit
    return out


_metadata_lookup_params_codec = _Codec(1, 3, _write_metadata_lookup_params, _read_metadata_lookup_params)
"""Wire codec for ``MetadataLookupParams`` (1 data words, 3 pointers)."""


def _write_metadata_search_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["title"])
    if v.get("author") is not None:
        s.set_text(1, v["author"])
    if v.get("language") is not None:
        s.set_text(2, v["language"])
    if v.get("marketplace") is not None:
        s.set_text(3, v["marketplace"])
    if v.get("limit") is not None:
        s.set_u32(0, v["limit"])
    if v.get("credential") is not None:
        _account_credential_codec.write(s.init_struct(4, 1, 2), v["credential"], caps)


def _read_metadata_search_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "title": s.get_text(0),
        "credential": _account_credential_codec.read(s.get_struct(4, 1, 2), caps),
    }
    author = s.get_text(1)
    if not (author == ""):
        out["author"] = author
    language = s.get_text(2)
    if not (language == ""):
        out["language"] = language
    marketplace = s.get_text(3)
    if not (marketplace == ""):
        out["marketplace"] = marketplace
    limit = s.get_u32(0)
    if not (limit == 0):
        out["limit"] = limit
    return out


_metadata_search_params_codec = _Codec(1, 5, _write_metadata_search_params, _read_metadata_search_params)
"""Wire codec for ``MetadataSearchParams`` (1 data words, 5 pointers)."""


def _write_metadata_chapters_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["identifiers"]), 1, 2)
    for item, elem in zip(items, v["identifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    if v.get("marketplace") is not None:
        s.set_text(1, v["marketplace"])
    if v.get("credential") is not None:
        _account_credential_codec.write(s.init_struct(2, 1, 2), v["credential"], caps)


def _read_metadata_chapters_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "identifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(0, 1, 2)],
        "credential": _account_credential_codec.read(s.get_struct(2, 1, 2), caps),
    }
    marketplace = s.get_text(1)
    if not (marketplace == ""):
        out["marketplace"] = marketplace
    return out


_metadata_chapters_params_codec = _Codec(0, 3, _write_metadata_chapters_params, _read_metadata_chapters_params)
"""Wire codec for ``MetadataChaptersParams`` (0 data words, 3 pointers)."""


def _write_metadata_record(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["title"])
    if v.get("subtitle") is not None:
        s.set_text(1, v["subtitle"])
    if v.get("description") is not None:
        s.set_text(2, v["description"])
    if v.get("coverUrl") is not None:
        s.set_text(3, v["coverUrl"])
    if v.get("url") is not None:
        s.set_text(4, v["url"])
    if v.get("publisher") is not None:
        s.set_text(5, v["publisher"])
    if v.get("lengthMinutes") is not None:
        s.set_u32(0, v["lengthMinutes"])
    if v.get("publishedAt") is not None:
        s.set_text(6, v["publishedAt"])
    items = s.init_struct_list(7, len(v["genres"]), 0, 1)
    for item, elem in zip(items, v["genres"], strict=True):
        _genre_label_codec.write(item, elem, caps)
    if v.get("language") is not None:
        s.set_text(8, v["language"])
    s.set_u16(2, _ord(A.ABRIDGEMENTS, v["abridgement"], "Abridgement"))
    s.set_u16(3, _ord(A.WORK_KINDS, v["workKind"], "WorkKind"))
    s.set_u16(4, _ord(A.EXPRESSION_KINDS, v["expressionKind"], "ExpressionKind"))
    s.set_u16(5, _ord(A.MEDIA_KINDS, v["mediaKind"], "MediaKind"))
    items = s.init_struct_list(9, len(v["identifiers"]), 1, 2)
    for item, elem in zip(items, v["identifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    items = s.init_struct_list(10, len(v["credits"]), 1, 2)
    for item, elem in zip(items, v["credits"], strict=True):
        _credit_codec.write(item, elem, caps)
    items = s.init_struct_list(11, len(v["seriesEntries"]), 0, 3)
    for item, elem in zip(items, v["seriesEntries"], strict=True):
        _series_entry_codec.write(item, elem, caps)
    if v.get("ratingOverall") is not None:
        s.set_f64(2, v["ratingOverall"])
    if v.get("ratingCount") is not None:
        s.set_u32(3, v["ratingCount"])


def _read_metadata_record(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "title": s.get_text(0),
        "genres": [_genre_label_codec.read(item, caps) for item in s.get_struct_list(7, 0, 1)],
        "abridgement": _from_ord(A.ABRIDGEMENTS, s.get_u16(2), "Abridgement"),
        "workKind": _from_ord(A.WORK_KINDS, s.get_u16(3), "WorkKind"),
        "expressionKind": _from_ord(A.EXPRESSION_KINDS, s.get_u16(4), "ExpressionKind"),
        "mediaKind": _from_ord(A.MEDIA_KINDS, s.get_u16(5), "MediaKind"),
        "identifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(9, 1, 2)],
        "credits": [_credit_codec.read(item, caps) for item in s.get_struct_list(10, 1, 2)],
        "seriesEntries": [_series_entry_codec.read(item, caps) for item in s.get_struct_list(11, 0, 3)],
    }
    subtitle = s.get_text(1)
    if not (subtitle == ""):
        out["subtitle"] = subtitle
    description = s.get_text(2)
    if not (description == ""):
        out["description"] = description
    cover_url = s.get_text(3)
    if not (cover_url == ""):
        out["coverUrl"] = cover_url
    url = s.get_text(4)
    if not (url == ""):
        out["url"] = url
    publisher = s.get_text(5)
    if not (publisher == ""):
        out["publisher"] = publisher
    length_minutes = s.get_u32(0)
    if not (length_minutes == 0):
        out["lengthMinutes"] = length_minutes
    published_at = s.get_text(6)
    if not (published_at == ""):
        out["publishedAt"] = published_at
    language = s.get_text(8)
    if not (language == ""):
        out["language"] = language
    rating_overall = s.get_f64(2)
    if not (rating_overall == 0):
        out["ratingOverall"] = rating_overall
    rating_count = s.get_u32(3)
    if not (rating_count == 0):
        out["ratingCount"] = rating_count
    return out


_metadata_record_codec = _Codec(3, 12, _write_metadata_record, _read_metadata_record)
"""Wire codec for ``MetadataRecord`` (3 data words, 12 pointers)."""


def _write_metadata_records(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["records"]), 3, 12)
    for item, elem in zip(items, v["records"], strict=True):
        _metadata_record_codec.write(item, elem, caps)


def _read_metadata_records(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "records": [_metadata_record_codec.read(item, caps) for item in s.get_struct_list(0, 3, 12)],
    }


_metadata_records_codec = _Codec(0, 1, _write_metadata_records, _read_metadata_records)
"""Wire codec for ``MetadataRecords`` (0 data words, 1 pointers)."""


def _write_metadata_records_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _metadata_records_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown MetadataRecordsReply union member: {kind}")


def _read_metadata_records_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _metadata_records_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown MetadataRecordsReply union member: {disc}")


_metadata_records_reply_codec = _Codec(1, 1, _write_metadata_records_reply, _read_metadata_records_reply)
"""Wire codec for ``MetadataRecordsReply`` (1 data words, 1 pointers)."""


def _write_metadata_chapter(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["title"])
    s.set_u64(0, v["startMs"])
    if v.get("lengthMs") is not None:
        s.set_u64(1, v["lengthMs"])
    s.set_u32(4, v["depth"])


def _read_metadata_chapter(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "title": s.get_text(0),
        "startMs": s.get_u64(0),
        "depth": s.get_u32(4),
    }
    length_ms = s.get_u64(1)
    if not (length_ms == 0):
        out["lengthMs"] = length_ms
    return out


_metadata_chapter_codec = _Codec(3, 1, _write_metadata_chapter, _read_metadata_chapter)
"""Wire codec for ``MetadataChapter`` (3 data words, 1 pointers)."""


def _write_metadata_chapters(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["found"])
    items = s.init_struct_list(0, len(v["chapters"]), 3, 1)
    for item, elem in zip(items, v["chapters"], strict=True):
        _metadata_chapter_codec.write(item, elem, caps)
    if v.get("brandIntroMs") is not None:
        s.set_u64(1, v["brandIntroMs"])
    if v.get("brandOutroMs") is not None:
        s.set_u64(2, v["brandOutroMs"])
    if v.get("runtimeMs") is not None:
        s.set_u64(3, v["runtimeMs"])
    s.set_bool(1, v["accurate"])


def _read_metadata_chapters(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "found": s.get_bool(0),
        "chapters": [_metadata_chapter_codec.read(item, caps) for item in s.get_struct_list(0, 3, 1)],
        "accurate": s.get_bool(1),
    }
    brand_intro_ms = s.get_u64(1)
    if not (brand_intro_ms == 0):
        out["brandIntroMs"] = brand_intro_ms
    brand_outro_ms = s.get_u64(2)
    if not (brand_outro_ms == 0):
        out["brandOutroMs"] = brand_outro_ms
    runtime_ms = s.get_u64(3)
    if not (runtime_ms == 0):
        out["runtimeMs"] = runtime_ms
    return out


_metadata_chapters_codec = _Codec(4, 1, _write_metadata_chapters, _read_metadata_chapters)
"""Wire codec for ``MetadataChapters`` (4 data words, 1 pointers)."""


def _write_metadata_chapters_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _metadata_chapters_codec.write(s.init_struct(0, 4, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown MetadataChaptersReply union member: {kind}")


def _read_metadata_chapters_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _metadata_chapters_codec.read(s.get_struct(0, 4, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown MetadataChaptersReply union member: {disc}")


_metadata_chapters_reply_codec = _Codec(1, 1, _write_metadata_chapters_reply, _read_metadata_chapters_reply)
"""Wire codec for ``MetadataChaptersReply`` (1 data words, 1 pointers)."""


def _write_metadata_editions_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["identifiers"]), 1, 2)
    for item, elem in zip(items, v["identifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    s.set_u16_list(1, [_ord(A.MEDIA_KINDS, v, "MediaKind") for v in v["mediaKinds"]])
    if v.get("credential") is not None:
        _account_credential_codec.write(s.init_struct(2, 1, 2), v["credential"], caps)


def _read_metadata_editions_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "identifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(0, 1, 2)],
        "mediaKinds": [_from_ord(A.MEDIA_KINDS, v, "MediaKind") for v in s.get_u16_list(1)],
        "credential": _account_credential_codec.read(s.get_struct(2, 1, 2), caps),
    }


_metadata_editions_params_codec = _Codec(0, 3, _write_metadata_editions_params, _read_metadata_editions_params)
"""Wire codec for ``MetadataEditionsParams`` (0 data words, 3 pointers)."""


def _write_metadata_edition_group(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("identifier") is not None:
        _identifier_codec.write(s.init_struct(0, 1, 2), v["identifier"], caps)
    items = s.init_struct_list(1, len(v["workIdentifiers"]), 1, 2)
    for item, elem in zip(items, v["workIdentifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    items = s.init_struct_list(2, len(v["editions"]), 3, 12)
    for item, elem in zip(items, v["editions"], strict=True):
        _metadata_record_codec.write(item, elem, caps)
    items = s.init_struct_list(3, len(v["otherIdentifiers"]), 1, 2)
    for item, elem in zip(items, v["otherIdentifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)


def _read_metadata_edition_group(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "identifier": _identifier_codec.read(s.get_struct(0, 1, 2), caps),
        "workIdentifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(1, 1, 2)],
        "editions": [_metadata_record_codec.read(item, caps) for item in s.get_struct_list(2, 3, 12)],
        "otherIdentifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(3, 1, 2)],
    }


_metadata_edition_group_codec = _Codec(0, 4, _write_metadata_edition_group, _read_metadata_edition_group)
"""Wire codec for ``MetadataEditionGroup`` (0 data words, 4 pointers)."""


def _write_metadata_editions(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["groups"]), 0, 4)
    for item, elem in zip(items, v["groups"], strict=True):
        _metadata_edition_group_codec.write(item, elem, caps)


def _read_metadata_editions(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "groups": [_metadata_edition_group_codec.read(item, caps) for item in s.get_struct_list(0, 0, 4)],
    }


_metadata_editions_codec = _Codec(0, 1, _write_metadata_editions, _read_metadata_editions)
"""Wire codec for ``MetadataEditions`` (0 data words, 1 pointers)."""


def _write_metadata_editions_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _metadata_editions_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown MetadataEditionsReply union member: {kind}")


def _read_metadata_editions_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _metadata_editions_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown MetadataEditionsReply union member: {disc}")


_metadata_editions_reply_codec = _Codec(1, 1, _write_metadata_editions_reply, _read_metadata_editions_reply)
"""Wire codec for ``MetadataEditionsReply`` (1 data words, 1 pointers)."""


def _write_metadata_passages_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["identifiers"]), 1, 2)
    for item, elem in zip(items, v["identifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    s.set_text_list(1, v["languages"])


def _read_metadata_passages_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "identifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(0, 1, 2)],
        "languages": s.get_text_list(1),
    }


_metadata_passages_params_codec = _Codec(0, 2, _write_metadata_passages_params, _read_metadata_passages_params)
"""Wire codec for ``MetadataPassagesParams`` (0 data words, 2 pointers)."""


def _write_metadata_passage(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.PASSAGE_KINDS, v["kind"], "PassageKind"))
    s.set_text(0, v["language"])
    s.set_text(1, v["text"])
    s.set_text(2, v["sourceUrl"])
    s.set_text(3, v["revision"])
    s.set_text(4, v["licence"])
    s.set_text(5, v["title"])


def _read_metadata_passage(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "kind": _from_ord(A.PASSAGE_KINDS, s.get_u16(0), "PassageKind"),
        "language": s.get_text(0),
        "text": s.get_text(1),
        "sourceUrl": s.get_text(2),
        "revision": s.get_text(3),
        "licence": s.get_text(4),
        "title": s.get_text(5),
    }


_metadata_passage_codec = _Codec(1, 6, _write_metadata_passage, _read_metadata_passage)
"""Wire codec for ``MetadataPassage`` (1 data words, 6 pointers)."""


def _write_metadata_passages(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["passages"]), 1, 6)
    for item, elem in zip(items, v["passages"], strict=True):
        _metadata_passage_codec.write(item, elem, caps)


def _read_metadata_passages(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "passages": [_metadata_passage_codec.read(item, caps) for item in s.get_struct_list(0, 1, 6)],
    }


_metadata_passages_codec = _Codec(0, 1, _write_metadata_passages, _read_metadata_passages)
"""Wire codec for ``MetadataPassages`` (0 data words, 1 pointers)."""


def _write_metadata_passages_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _metadata_passages_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown MetadataPassagesReply union member: {kind}")


def _read_metadata_passages_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _metadata_passages_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown MetadataPassagesReply union member: {disc}")


_metadata_passages_reply_codec = _Codec(1, 1, _write_metadata_passages_reply, _read_metadata_passages_reply)
"""Wire codec for ``MetadataPassagesReply`` (1 data words, 1 pointers)."""


def _write_person_id(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["source"])
    s.set_text(1, v["value"])
    if v.get("marketplace") is not None:
        s.set_text(2, v["marketplace"])


def _read_person_id(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "source": s.get_text(0),
        "value": s.get_text(1),
    }
    marketplace = s.get_text(2)
    if not (marketplace == ""):
        out["marketplace"] = marketplace
    return out


_person_id_codec = _Codec(0, 3, _write_person_id, _read_person_id)
"""Wire codec for ``PersonId`` (0 data words, 3 pointers)."""


def _write_metadata_person_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_u16_list(1, [_ord(A.CREDIT_ROLES, v, "CreditRole") for v in v["roles"]])
    items = s.init_struct_list(2, len(v["ids"]), 0, 3)
    for item, elem in zip(items, v["ids"], strict=True):
        _person_id_codec.write(item, elem, caps)
    items = s.init_struct_list(3, len(v["workIdentifiers"]), 1, 2)
    for item, elem in zip(items, v["workIdentifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    s.set_text_list(4, v["languages"])


def _read_metadata_person_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "roles": [_from_ord(A.CREDIT_ROLES, v, "CreditRole") for v in s.get_u16_list(1)],
        "ids": [_person_id_codec.read(item, caps) for item in s.get_struct_list(2, 0, 3)],
        "workIdentifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(3, 1, 2)],
        "languages": s.get_text_list(4),
    }


_metadata_person_params_codec = _Codec(0, 5, _write_metadata_person_params, _read_metadata_person_params)
"""Wire codec for ``MetadataPersonParams`` (0 data words, 5 pointers)."""


def _write_person_biography(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["language"])
    s.set_text(1, v["text"])
    s.set_text(2, v["sourceName"])
    if v.get("sourceUrl") is not None:
        s.set_text(3, v["sourceUrl"])
    if v.get("revision") is not None:
        s.set_text(4, v["revision"])
    if v.get("licence") is not None:
        s.set_text(5, v["licence"])


def _read_person_biography(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "language": s.get_text(0),
        "text": s.get_text(1),
        "sourceName": s.get_text(2),
    }
    source_url = s.get_text(3)
    if not (source_url == ""):
        out["sourceUrl"] = source_url
    revision = s.get_text(4)
    if not (revision == ""):
        out["revision"] = revision
    licence = s.get_text(5)
    if not (licence == ""):
        out["licence"] = licence
    return out


_person_biography_codec = _Codec(0, 6, _write_person_biography, _read_person_biography)
"""Wire codec for ``PersonBiography`` (0 data words, 6 pointers)."""


def _write_person_picture(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["imageUrl"])
    s.set_text(1, v["sourceName"])
    if v.get("sourceUrl") is not None:
        s.set_text(2, v["sourceUrl"])
    if v.get("credit") is not None:
        s.set_text(3, v["credit"])
    if v.get("licence") is not None:
        s.set_text(4, v["licence"])


def _read_person_picture(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "imageUrl": s.get_text(0),
        "sourceName": s.get_text(1),
    }
    source_url = s.get_text(2)
    if not (source_url == ""):
        out["sourceUrl"] = source_url
    credit = s.get_text(3)
    if not (credit == ""):
        out["credit"] = credit
    licence = s.get_text(4)
    if not (licence == ""):
        out["licence"] = licence
    return out


_person_picture_codec = _Codec(0, 5, _write_person_picture, _read_person_picture)
"""Wire codec for ``PersonPicture`` (0 data words, 5 pointers)."""


def _write_metadata_person(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["biographies"]), 0, 6)
    for item, elem in zip(items, v["biographies"], strict=True):
        _person_biography_codec.write(item, elem, caps)
    items = s.init_struct_list(1, len(v["pictures"]), 0, 5)
    for item, elem in zip(items, v["pictures"], strict=True):
        _person_picture_codec.write(item, elem, caps)


def _read_metadata_person(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "biographies": [_person_biography_codec.read(item, caps) for item in s.get_struct_list(0, 0, 6)],
        "pictures": [_person_picture_codec.read(item, caps) for item in s.get_struct_list(1, 0, 5)],
    }


_metadata_person_codec = _Codec(0, 2, _write_metadata_person, _read_metadata_person)
"""Wire codec for ``MetadataPerson`` (0 data words, 2 pointers)."""


def _write_metadata_person_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _metadata_person_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown MetadataPersonReply union member: {kind}")


def _read_metadata_person_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _metadata_person_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown MetadataPersonReply union member: {disc}")


_metadata_person_reply_codec = _Codec(1, 1, _write_metadata_person_reply, _read_metadata_person_reply)
"""Wire codec for ``MetadataPersonReply`` (1 data words, 1 pointers)."""


def _write_media_download_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["urls"])
    s.set_u32(0, v["maxBytes"])
    items = s.init_struct_list(1, len(v["conditions"]), 0, 2)
    for item, elem in zip(items, v["conditions"], strict=True):
        _download_condition_codec.write(item, elem, caps)
    s.set_u16(2, _ord(A.REMOTE_MEDIAS, v["media"], "RemoteMedia"))
    s.set_u64(1, v["rangeStart"])
    s.set_u32(4, v["rangeLength"])


def _read_media_download_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "urls": s.get_text_list(0),
        "maxBytes": s.get_u32(0),
        "conditions": [_download_condition_codec.read(item, caps) for item in s.get_struct_list(1, 0, 2)],
        "media": _from_ord(A.REMOTE_MEDIAS, s.get_u16(2), "RemoteMedia"),
        "rangeStart": s.get_u64(1),
        "rangeLength": s.get_u32(4),
    }


_media_download_params_codec = _Codec(3, 2, _write_media_download_params, _read_media_download_params)
"""Wire codec for ``MediaDownloadParams`` (3 data words, 2 pointers)."""


def _write_download_condition(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("ifNoneMatch") is not None:
        s.set_text(0, v["ifNoneMatch"])
    if v.get("ifModifiedSince") is not None:
        s.set_text(1, v["ifModifiedSince"])


def _read_download_condition(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    if_none_match = s.get_text(0)
    if not (if_none_match == ""):
        out["ifNoneMatch"] = if_none_match
    if_modified_since = s.get_text(1)
    if not (if_modified_since == ""):
        out["ifModifiedSince"] = if_modified_since
    return out


_download_condition_codec = _Codec(0, 2, _write_download_condition, _read_download_condition)
"""Wire codec for ``DownloadCondition`` (0 data words, 2 pointers)."""


def _write_download_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["url"])
    s.set_bool(0, v["stored"])
    if v.get("contentType") is not None:
        s.set_text(1, v["contentType"])
    if v.get("error") is not None:
        s.set_text(2, v["error"])
    s.set_bool(1, v["notModified"])
    if v.get("etag") is not None:
        s.set_text(3, v["etag"])
    if v.get("lastModified") is not None:
        s.set_text(4, v["lastModified"])
    if v.get("cacheControl") is not None:
        s.set_text(5, v["cacheControl"])
    if v.get("expires") is not None:
        s.set_text(6, v["expires"])
    if v.get("date") is not None:
        s.set_text(7, v["date"])
    if v.get("age") is not None:
        s.set_text(8, v["age"])
    if v.get("status") is not None:
        s.set_u16(1, v["status"])
    if v.get("completeLength") is not None:
        s.set_u64(1, v["completeLength"])


def _read_download_result(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "url": s.get_text(0),
        "stored": s.get_bool(0),
        "notModified": s.get_bool(1),
    }
    content_type = s.get_text(1)
    if not (content_type == ""):
        out["contentType"] = content_type
    error = s.get_text(2)
    if not (error == ""):
        out["error"] = error
    etag = s.get_text(3)
    if not (etag == ""):
        out["etag"] = etag
    last_modified = s.get_text(4)
    if not (last_modified == ""):
        out["lastModified"] = last_modified
    cache_control = s.get_text(5)
    if not (cache_control == ""):
        out["cacheControl"] = cache_control
    expires = s.get_text(6)
    if not (expires == ""):
        out["expires"] = expires
    date = s.get_text(7)
    if not (date == ""):
        out["date"] = date
    age = s.get_text(8)
    if not (age == ""):
        out["age"] = age
    status = s.get_u16(1)
    if not (status == 0):
        out["status"] = status
    complete_length = s.get_u64(1)
    if not (complete_length == 0):
        out["completeLength"] = complete_length
    return out


_download_result_codec = _Codec(2, 9, _write_download_result, _read_download_result)
"""Wire codec for ``DownloadResult`` (2 data words, 9 pointers)."""


def _write_download_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["downloads"]), 2, 9)
    for item, elem in zip(items, v["downloads"], strict=True):
        _download_result_codec.write(item, elem, caps)


def _read_download_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "downloads": [_download_result_codec.read(item, caps) for item in s.get_struct_list(0, 2, 9)],
    }


_download_results_codec = _Codec(0, 1, _write_download_results, _read_download_results)
"""Wire codec for ``DownloadResults`` (0 data words, 1 pointers)."""


def _write_download_results_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _download_results_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown DownloadResultsReply union member: {kind}")


def _read_download_results_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _download_results_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown DownloadResultsReply union member: {disc}")


_download_results_reply_codec = _Codec(1, 1, _write_download_results_reply, _read_download_results_reply)
"""Wire codec for ``DownloadResultsReply`` (1 data words, 1 pointers)."""


def _write_metadata_file_record(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16_list(0, [_ord(A.METADATA_FIELDS, v, "MetadataField") for v in v["present"]])
    if v.get("title") is not None:
        s.set_text(1, v["title"])
    if v.get("subtitle") is not None:
        s.set_text(2, v["subtitle"])
    if v.get("description") is not None:
        s.set_text(3, v["description"])
    if v.get("publisher") is not None:
        s.set_text(4, v["publisher"])
    if v.get("publishedAt") is not None:
        s.set_text(5, v["publishedAt"])
    if v.get("language") is not None:
        s.set_text(6, v["language"])
    s.set_text_list(7, v["genres"])
    s.set_text_list(8, v["tags"])
    s.set_u16(0, _ord(A.ABRIDGEMENTS, v["abridgement"], "Abridgement"))
    s.set_u16(1, _ord(A.EXPRESSION_KINDS, v["expressionKind"], "ExpressionKind"))
    items = s.init_struct_list(9, len(v["identifiers"]), 1, 2)
    for item, elem in zip(items, v["identifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    items = s.init_struct_list(10, len(v["credits"]), 1, 2)
    for item, elem in zip(items, v["credits"], strict=True):
        _credit_codec.write(item, elem, caps)
    s.set_u16_list(11, [_ord(A.CREDIT_ROLES, v, "CreditRole") for v in v["creditRoles"]])
    items = s.init_struct_list(12, len(v["seriesEntries"]), 0, 3)
    for item, elem in zip(items, v["seriesEntries"], strict=True):
        _series_entry_codec.write(item, elem, caps)
    items = s.init_struct_list(13, len(v["chapters"]), 3, 1)
    for item, elem in zip(items, v["chapters"], strict=True):
        _metadata_chapter_codec.write(item, elem, caps)
    if v.get("durationMs") is not None:
        s.set_u64(1, v["durationMs"])
    s.set_u16(2, _ord(A.EXPLICITNESSS, v["explicitness"], "Explicitness"))


def _read_metadata_file_record(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "present": [_from_ord(A.METADATA_FIELDS, v, "MetadataField") for v in s.get_u16_list(0)],
        "genres": s.get_text_list(7),
        "tags": s.get_text_list(8),
        "abridgement": _from_ord(A.ABRIDGEMENTS, s.get_u16(0), "Abridgement"),
        "expressionKind": _from_ord(A.EXPRESSION_KINDS, s.get_u16(1), "ExpressionKind"),
        "identifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(9, 1, 2)],
        "credits": [_credit_codec.read(item, caps) for item in s.get_struct_list(10, 1, 2)],
        "creditRoles": [_from_ord(A.CREDIT_ROLES, v, "CreditRole") for v in s.get_u16_list(11)],
        "seriesEntries": [_series_entry_codec.read(item, caps) for item in s.get_struct_list(12, 0, 3)],
        "chapters": [_metadata_chapter_codec.read(item, caps) for item in s.get_struct_list(13, 3, 1)],
        "explicitness": _from_ord(A.EXPLICITNESSS, s.get_u16(2), "Explicitness"),
    }
    title = s.get_text(1)
    if not (title == ""):
        out["title"] = title
    subtitle = s.get_text(2)
    if not (subtitle == ""):
        out["subtitle"] = subtitle
    description = s.get_text(3)
    if not (description == ""):
        out["description"] = description
    publisher = s.get_text(4)
    if not (publisher == ""):
        out["publisher"] = publisher
    published_at = s.get_text(5)
    if not (published_at == ""):
        out["publishedAt"] = published_at
    language = s.get_text(6)
    if not (language == ""):
        out["language"] = language
    duration_ms = s.get_u64(1)
    if not (duration_ms == 0):
        out["durationMs"] = duration_ms
    return out


_metadata_file_record_codec = _Codec(2, 14, _write_metadata_file_record, _read_metadata_file_record)
"""Wire codec for ``MetadataFileRecord`` (2 data words, 14 pointers)."""


def _write_metadata_file_parse_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["dialect"])
    s.set_text(1, v["fileName"])
    s.set_data(2, v["bytes"])


def _read_metadata_file_parse_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "dialect": s.get_text(0),
        "fileName": s.get_text(1),
        "bytes": s.get_data(2),
    }


_metadata_file_parse_params_codec = _Codec(0, 3, _write_metadata_file_parse_params, _read_metadata_file_parse_params)
"""Wire codec for ``MetadataFileParseParams`` (0 data words, 3 pointers)."""


def _write_metadata_file_parsed(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("record") is not None:
        _metadata_file_record_codec.write(s.init_struct(0, 2, 14), v["record"], caps)


def _read_metadata_file_parsed(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "record": _metadata_file_record_codec.read(s.get_struct(0, 2, 14), caps),
    }


_metadata_file_parsed_codec = _Codec(0, 1, _write_metadata_file_parsed, _read_metadata_file_parsed)
"""Wire codec for ``MetadataFileParsed`` (0 data words, 1 pointers)."""


def _write_metadata_file_parse_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _metadata_file_parsed_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown MetadataFileParseReply union member: {kind}")


def _read_metadata_file_parse_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _metadata_file_parsed_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown MetadataFileParseReply union member: {disc}")


_metadata_file_parse_reply_codec = _Codec(1, 1, _write_metadata_file_parse_reply, _read_metadata_file_parse_reply)
"""Wire codec for ``MetadataFileParseReply`` (1 data words, 1 pointers)."""


def _write_metadata_audio_file(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_u64(0, v["durationMs"])


def _read_metadata_audio_file(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "durationMs": s.get_u64(0),
    }


_metadata_audio_file_codec = _Codec(1, 1, _write_metadata_audio_file, _read_metadata_audio_file)
"""Wire codec for ``MetadataAudioFile`` (1 data words, 1 pointers)."""


def _write_metadata_file_render_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["dialect"])
    if v.get("record") is not None:
        _metadata_file_record_codec.write(s.init_struct(1, 2, 14), v["record"], caps)
    s.set_u16_list(2, [_ord(A.METADATA_FIELDS, v, "MetadataField") for v in v["fields"]])
    s.set_data(3, v["existing"])
    items = s.init_struct_list(4, len(v["audioFiles"]), 1, 1)
    for item, elem in zip(items, v["audioFiles"], strict=True):
        _metadata_audio_file_codec.write(item, elem, caps)


def _read_metadata_file_render_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "dialect": s.get_text(0),
        "record": _metadata_file_record_codec.read(s.get_struct(1, 2, 14), caps),
        "fields": [_from_ord(A.METADATA_FIELDS, v, "MetadataField") for v in s.get_u16_list(2)],
        "existing": s.get_data(3),
        "audioFiles": [_metadata_audio_file_codec.read(item, caps) for item in s.get_struct_list(4, 1, 1)],
    }


_metadata_file_render_params_codec = _Codec(0, 5, _write_metadata_file_render_params, _read_metadata_file_render_params)
"""Wire codec for ``MetadataFileRenderParams`` (0 data words, 5 pointers)."""


def _write_metadata_file_rendered(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_data(0, v["bytes"])


def _read_metadata_file_rendered(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "bytes": s.get_data(0),
    }


_metadata_file_rendered_codec = _Codec(0, 1, _write_metadata_file_rendered, _read_metadata_file_rendered)
"""Wire codec for ``MetadataFileRendered`` (0 data words, 1 pointers)."""


def _write_metadata_file_render_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _metadata_file_rendered_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown MetadataFileRenderReply union member: {kind}")


def _read_metadata_file_render_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _metadata_file_rendered_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown MetadataFileRenderReply union member: {disc}")


_metadata_file_render_reply_codec = _Codec(1, 1, _write_metadata_file_render_reply, _read_metadata_file_render_reply)
"""Wire codec for ``MetadataFileRenderReply`` (1 data words, 1 pointers)."""


def _write_notification_field(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_text(1, v["value"])


def _read_notification_field(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "value": s.get_text(1),
    }


_notification_field_codec = _Codec(0, 2, _write_notification_field, _read_notification_field)
"""Wire codec for ``NotificationField`` (0 data words, 2 pointers)."""


def _write_notification_message(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["notificationId"])
    s.set_text(1, v["notificationType"])
    s.set_u16(0, _ord(A.NOTIFICATION_SEVERITYS, v["severity"], "NotificationSeverity"))
    s.set_text(2, v["title"])
    s.set_text(3, v["text"])
    if v.get("markdown") is not None:
        s.set_text(4, v["markdown"])
    if v.get("html") is not None:
        s.set_text(5, v["html"])
    if v.get("link") is not None:
        s.set_text(6, v["link"])
    items = s.init_struct_list(7, len(v["fields"]), 0, 2)
    for item, elem in zip(items, v["fields"], strict=True):
        _notification_field_codec.write(item, elem, caps)
    if v.get("groupKey") is not None:
        s.set_text(8, v["groupKey"])
    s.set_u16(1, _ord(A.NOTIFICATION_ALERT_ACTIONS, v["alertAction"], "NotificationAlertAction"))
    if v.get("alertKey") is not None:
        s.set_text(9, v["alertKey"])
    s.set_bool(32, v["sensitive"])
    if v.get("libraryOrigin") is not None:
        s.set_text(10, v["libraryOrigin"])
    if v.get("unsubscribeUrl") is not None:
        s.set_text(11, v["unsubscribeUrl"])


def _read_notification_message(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "notificationId": s.get_text(0),
        "notificationType": s.get_text(1),
        "severity": _from_ord(A.NOTIFICATION_SEVERITYS, s.get_u16(0), "NotificationSeverity"),
        "title": s.get_text(2),
        "text": s.get_text(3),
        "fields": [_notification_field_codec.read(item, caps) for item in s.get_struct_list(7, 0, 2)],
        "alertAction": _from_ord(A.NOTIFICATION_ALERT_ACTIONS, s.get_u16(1), "NotificationAlertAction"),
        "sensitive": s.get_bool(32),
    }
    markdown = s.get_text(4)
    if not (markdown == ""):
        out["markdown"] = markdown
    html = s.get_text(5)
    if not (html == ""):
        out["html"] = html
    link = s.get_text(6)
    if not (link == ""):
        out["link"] = link
    group_key = s.get_text(8)
    if not (group_key == ""):
        out["groupKey"] = group_key
    alert_key = s.get_text(9)
    if not (alert_key == ""):
        out["alertKey"] = alert_key
    library_origin = s.get_text(10)
    if not (library_origin == ""):
        out["libraryOrigin"] = library_origin
    unsubscribe_url = s.get_text(11)
    if not (unsubscribe_url == ""):
        out["unsubscribeUrl"] = unsubscribe_url
    return out


_notification_message_codec = _Codec(1, 12, _write_notification_message, _read_notification_message)
"""Wire codec for ``NotificationMessage`` (1 data words, 12 pointers)."""


def _write_notify_destination(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.NOTIFY_DESTINATION_KINDS, v["kind"], "NotifyDestinationKind"))
    s.set_text(0, v["destinationId"])
    s.set_text(1, v["addressJson"])


def _read_notify_destination(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "kind": _from_ord(A.NOTIFY_DESTINATION_KINDS, s.get_u16(0), "NotifyDestinationKind"),
        "destinationId": s.get_text(0),
        "addressJson": s.get_text(1),
    }


_notify_destination_codec = _Codec(1, 2, _write_notify_destination, _read_notify_destination)
"""Wire codec for ``NotifyDestination`` (1 data words, 2 pointers)."""


def _write_message_theme_logo(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_data(0, v["png"])
    s.set_u16(0, v["width"])
    s.set_u16(1, v["height"])
    s.set_text(1, v["alt"])


def _read_message_theme_logo(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "png": s.get_data(0),
        "width": s.get_u16(0),
        "height": s.get_u16(1),
        "alt": s.get_text(1),
    }


_message_theme_logo_codec = _Codec(1, 2, _write_message_theme_logo, _read_message_theme_logo)
"""Wire codec for ``MessageThemeLogo`` (1 data words, 2 pointers)."""


def _write_message_theme(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["revision"])
    s.set_text(1, v["name"])
    s.set_text(2, v["page"])
    s.set_text(3, v["card"])
    s.set_text(4, v["panel"])
    s.set_text(5, v["text"])
    s.set_text(6, v["mutedText"])
    s.set_text(7, v["accent"])
    s.set_text(8, v["line"])
    s.set_text(9, v["buttonBackground"])
    s.set_text(10, v["buttonText"])
    s.set_text(11, v["headingFont"])
    s.set_text(12, v["bodyFont"])
    s.set_u16(0, v["cornerRadiusPx"])
    if v.get("logo") is not None:
        _message_theme_logo_codec.write(s.init_struct(13, 1, 2), v["logo"], caps)


def _read_message_theme(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "revision": s.get_text(0),
        "name": s.get_text(1),
        "page": s.get_text(2),
        "card": s.get_text(3),
        "panel": s.get_text(4),
        "text": s.get_text(5),
        "mutedText": s.get_text(6),
        "accent": s.get_text(7),
        "line": s.get_text(8),
        "buttonBackground": s.get_text(9),
        "buttonText": s.get_text(10),
        "headingFont": s.get_text(11),
        "bodyFont": s.get_text(12),
        "cornerRadiusPx": s.get_u16(0),
        "logo": _message_theme_logo_codec.read(s.get_struct(13, 1, 2), caps),
    }


_message_theme_codec = _Codec(1, 14, _write_message_theme, _read_message_theme)
"""Wire codec for ``MessageTheme`` (1 data words, 14 pointers)."""


def _write_notify_send_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("message") is not None:
        _notification_message_codec.write(s.init_struct(0, 1, 12), v["message"], caps)
    if v.get("destination") is not None:
        _notify_destination_codec.write(s.init_struct(1, 1, 2), v["destination"], caps)
    s.set_text_list(2, v["recipients"])
    if v.get("theme") is not None:
        _message_theme_codec.write(s.init_struct(3, 1, 14), v["theme"], caps)


def _read_notify_send_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "message": _notification_message_codec.read(s.get_struct(0, 1, 12), caps),
        "destination": _notify_destination_codec.read(s.get_struct(1, 1, 2), caps),
        "recipients": s.get_text_list(2),
        "theme": _message_theme_codec.read(s.get_struct(3, 1, 14), caps),
    }


_notify_send_params_codec = _Codec(0, 4, _write_notify_send_params, _read_notify_send_params)
"""Wire codec for ``NotifySendParams`` (0 data words, 4 pointers)."""


def _write_notify_recipient_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["recipient"])
    s.set_text(1, v["label"])
    s.set_u16(0, _ord(A.NOTIFY_SEND_STATES, v["state"], "NotifySendState"))
    if v.get("code") is not None:
        s.set_text(2, v["code"])


def _read_notify_recipient_result(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "recipient": s.get_text(0),
        "label": s.get_text(1),
        "state": _from_ord(A.NOTIFY_SEND_STATES, s.get_u16(0), "NotifySendState"),
    }
    code = s.get_text(2)
    if not (code == ""):
        out["code"] = code
    return out


_notify_recipient_result_codec = _Codec(1, 3, _write_notify_recipient_result, _read_notify_recipient_result)
"""Wire codec for ``NotifyRecipientResult`` (1 data words, 3 pointers)."""


def _write_notify_sent(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("providerId") is not None:
        s.set_text(0, v["providerId"])
    if v.get("place") is not None:
        s.set_text(1, v["place"])
    s.set_u16(0, _ord(A.NOTIFY_SEND_STATES, v["state"], "NotifySendState"))
    if v.get("messageId") is not None:
        s.set_text(2, v["messageId"])
    items = s.init_struct_list(3, len(v["recipients"]), 1, 3)
    for item, elem in zip(items, v["recipients"], strict=True):
        _notify_recipient_result_codec.write(item, elem, caps)


def _read_notify_sent(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "state": _from_ord(A.NOTIFY_SEND_STATES, s.get_u16(0), "NotifySendState"),
        "recipients": [_notify_recipient_result_codec.read(item, caps) for item in s.get_struct_list(3, 1, 3)],
    }
    provider_id = s.get_text(0)
    if not (provider_id == ""):
        out["providerId"] = provider_id
    place = s.get_text(1)
    if not (place == ""):
        out["place"] = place
    message_id = s.get_text(2)
    if not (message_id == ""):
        out["messageId"] = message_id
    return out


_notify_sent_codec = _Codec(1, 4, _write_notify_sent, _read_notify_sent)
"""Wire codec for ``NotifySent`` (1 data words, 4 pointers)."""


def _write_notify_delivery_report(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["eventId"])
    s.set_u16(0, _ord(A.NOTIFY_REPORT_KINDS, v["kind"], "NotifyReportKind"))
    s.set_text(1, v["message"])
    if v.get("recipient") is not None:
        s.set_text(2, v["recipient"])
    if v.get("code") is not None:
        s.set_text(3, v["code"])
    s.set_u64(1, v["occurredAtMs"])


def _read_notify_delivery_report(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "eventId": s.get_text(0),
        "kind": _from_ord(A.NOTIFY_REPORT_KINDS, s.get_u16(0), "NotifyReportKind"),
        "message": s.get_text(1),
        "occurredAtMs": s.get_u64(1),
    }
    recipient = s.get_text(2)
    if not (recipient == ""):
        out["recipient"] = recipient
    code = s.get_text(3)
    if not (code == ""):
        out["code"] = code
    return out


_notify_delivery_report_codec = _Codec(2, 4, _write_notify_delivery_report, _read_notify_delivery_report)
"""Wire codec for ``NotifyDeliveryReport`` (2 data words, 4 pointers)."""


def _write_notify_report_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["reports"]), 2, 4)
    for item, elem in zip(items, v["reports"], strict=True):
        _notify_delivery_report_codec.write(item, elem, caps)


def _read_notify_report_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "reports": [_notify_delivery_report_codec.read(item, caps) for item in s.get_struct_list(0, 2, 4)],
    }


_notify_report_params_codec = _Codec(0, 1, _write_notify_report_params, _read_notify_report_params)
"""Wire codec for ``NotifyReportParams`` (0 data words, 1 pointers)."""


def _write_notify_reported(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["recorded"])
    s.set_u32(1, v["ignored"])
    s.set_text_list(0, v["unmatched"])


def _read_notify_reported(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "recorded": s.get_u32(0),
        "ignored": s.get_u32(1),
        "unmatched": s.get_text_list(0),
    }


_notify_reported_codec = _Codec(1, 1, _write_notify_reported, _read_notify_reported)
"""Wire codec for ``NotifyReported`` (1 data words, 1 pointers)."""


def _write_notify_report_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _notify_reported_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown NotifyReportReply union member: {kind}")


def _read_notify_report_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _notify_reported_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown NotifyReportReply union member: {disc}")


_notify_report_reply_codec = _Codec(1, 1, _write_notify_report_reply, _read_notify_report_reply)
"""Wire codec for ``NotifyReportReply`` (1 data words, 1 pointers)."""


def _write_notify_send_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _notify_sent_codec.write(s.init_struct(0, 1, 4), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown NotifySendReply union member: {kind}")


def _read_notify_send_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _notify_sent_codec.read(s.get_struct(0, 1, 4), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown NotifySendReply union member: {disc}")


_notify_send_reply_codec = _Codec(1, 1, _write_notify_send_reply, _read_notify_send_reply)
"""Wire codec for ``NotifySendReply`` (1 data words, 1 pointers)."""


def _write_notify_validate_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["addressJson"])


def _read_notify_validate_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "addressJson": s.get_text(0),
    }


_notify_validate_params_codec = _Codec(0, 1, _write_notify_validate_params, _read_notify_validate_params)
"""Wire codec for ``NotifyValidateParams`` (0 data words, 1 pointers)."""


def _write_notify_validated(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["addressJson"])
    if v.get("label") is not None:
        s.set_text(1, v["label"])


def _read_notify_validated(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "addressJson": s.get_text(0),
    }
    label = s.get_text(1)
    if not (label == ""):
        out["label"] = label
    return out


_notify_validated_codec = _Codec(0, 2, _write_notify_validated, _read_notify_validated)
"""Wire codec for ``NotifyValidated`` (0 data words, 2 pointers)."""


def _write_notify_validate_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _notify_validated_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown NotifyValidateReply union member: {kind}")


def _read_notify_validate_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _notify_validated_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown NotifyValidateReply union member: {disc}")


_notify_validate_reply_codec = _Codec(1, 1, _write_notify_validate_reply, _read_notify_validate_reply)
"""Wire codec for ``NotifyValidateReply`` (1 data words, 1 pointers)."""


def _write_notify_deliverability_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("message") is not None:
        _notification_message_codec.write(s.init_struct(0, 1, 12), v["message"], caps)
    if v.get("theme") is not None:
        _message_theme_codec.write(s.init_struct(1, 1, 14), v["theme"], caps)


def _read_notify_deliverability_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "message": _notification_message_codec.read(s.get_struct(0, 1, 12), caps),
        "theme": _message_theme_codec.read(s.get_struct(1, 1, 14), caps),
    }


_notify_deliverability_params_codec = _Codec(0, 2, _write_notify_deliverability_params, _read_notify_deliverability_params)
"""Wire codec for ``NotifyDeliverabilityParams`` (0 data words, 2 pointers)."""


def _write_notify_deliverability_check(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["service"])
    s.set_u16(0, _ord(A.NOTIFY_CHECK_OUTCOMES, v["outcome"], "NotifyCheckOutcome"))
    s.set_text(1, v["summary"])
    if v.get("reportUrl") is not None:
        s.set_text(2, v["reportUrl"])


def _read_notify_deliverability_check(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "service": s.get_text(0),
        "outcome": _from_ord(A.NOTIFY_CHECK_OUTCOMES, s.get_u16(0), "NotifyCheckOutcome"),
        "summary": s.get_text(1),
    }
    report_url = s.get_text(2)
    if not (report_url == ""):
        out["reportUrl"] = report_url
    return out


_notify_deliverability_check_codec = _Codec(1, 3, _write_notify_deliverability_check, _read_notify_deliverability_check)
"""Wire codec for ``NotifyDeliverabilityCheck`` (1 data words, 3 pointers)."""


def _write_notify_deliverability_advice(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.NOTIFY_CHECK_OUTCOMES, v["outcome"], "NotifyCheckOutcome"))
    s.set_text(0, v["title"])
    s.set_text(1, v["detail"])
    s.set_text_list(2, v["sources"])


def _read_notify_deliverability_advice(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "outcome": _from_ord(A.NOTIFY_CHECK_OUTCOMES, s.get_u16(0), "NotifyCheckOutcome"),
        "title": s.get_text(0),
        "detail": s.get_text(1),
        "sources": s.get_text_list(2),
    }


_notify_deliverability_advice_codec = _Codec(1, 3, _write_notify_deliverability_advice, _read_notify_deliverability_advice)
"""Wire codec for ``NotifyDeliverabilityAdvice`` (1 data words, 3 pointers)."""


def _write_notify_deliverability_report(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["checks"]), 1, 3)
    for item, elem in zip(items, v["checks"], strict=True):
        _notify_deliverability_check_codec.write(item, elem, caps)
    items = s.init_struct_list(1, len(v["advice"]), 1, 3)
    for item, elem in zip(items, v["advice"], strict=True):
        _notify_deliverability_advice_codec.write(item, elem, caps)


def _read_notify_deliverability_report(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "checks": [_notify_deliverability_check_codec.read(item, caps) for item in s.get_struct_list(0, 1, 3)],
        "advice": [_notify_deliverability_advice_codec.read(item, caps) for item in s.get_struct_list(1, 1, 3)],
    }


_notify_deliverability_report_codec = _Codec(0, 2, _write_notify_deliverability_report, _read_notify_deliverability_report)
"""Wire codec for ``NotifyDeliverabilityReport`` (0 data words, 2 pointers)."""


def _write_notify_deliverability_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _notify_deliverability_report_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown NotifyDeliverabilityReply union member: {kind}")


def _read_notify_deliverability_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _notify_deliverability_report_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown NotifyDeliverabilityReply union member: {disc}")


_notify_deliverability_reply_codec = _Codec(1, 1, _write_notify_deliverability_reply, _read_notify_deliverability_reply)
"""Wire codec for ``NotifyDeliverabilityReply`` (1 data words, 1 pointers)."""


def _write_notify_raise_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["notificationType"])
    items = s.init_struct_list(1, len(v["fields"]), 0, 2)
    for item, elem in zip(items, v["fields"], strict=True):
        _notification_field_codec.write(item, elem, caps)
    if v.get("patronId") is not None:
        s.set_text(2, v["patronId"])
    if v.get("linkPath") is not None:
        s.set_text(3, v["linkPath"])
    if v.get("groupKey") is not None:
        s.set_text(4, v["groupKey"])
    s.set_u16(0, _ord(A.NOTIFICATION_ALERT_ACTIONS, v["alertAction"], "NotificationAlertAction"))
    if v.get("alertKey") is not None:
        s.set_text(5, v["alertKey"])


def _read_notify_raise_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "notificationType": s.get_text(0),
        "fields": [_notification_field_codec.read(item, caps) for item in s.get_struct_list(1, 0, 2)],
        "alertAction": _from_ord(A.NOTIFICATION_ALERT_ACTIONS, s.get_u16(0), "NotificationAlertAction"),
    }
    patron_id = s.get_text(2)
    if not (patron_id == ""):
        out["patronId"] = patron_id
    link_path = s.get_text(3)
    if not (link_path == ""):
        out["linkPath"] = link_path
    group_key = s.get_text(4)
    if not (group_key == ""):
        out["groupKey"] = group_key
    alert_key = s.get_text(5)
    if not (alert_key == ""):
        out["alertKey"] = alert_key
    return out


_notify_raise_params_codec = _Codec(1, 6, _write_notify_raise_params, _read_notify_raise_params)
"""Wire codec for ``NotifyRaiseParams`` (1 data words, 6 pointers)."""


def _write_notify_raised(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["notificationId"])


def _read_notify_raised(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "notificationId": s.get_text(0),
    }


_notify_raised_codec = _Codec(0, 1, _write_notify_raised, _read_notify_raised)
"""Wire codec for ``NotifyRaised`` (0 data words, 1 pointers)."""


def _write_notify_raise_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _notify_raised_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown NotifyRaiseReply union member: {kind}")


def _read_notify_raise_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _notify_raised_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown NotifyRaiseReply union member: {disc}")


_notify_raise_reply_codec = _Codec(1, 1, _write_notify_raise_reply, _read_notify_raise_reply)
"""Wire codec for ``NotifyRaiseReply`` (1 data words, 1 pointers)."""


def _write_data_point(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["blobs"]), 1, 1)
    for item, elem in zip(items, v["blobs"], strict=True):
        _data_point_value_codec.write(item, elem, caps)
    s.set_f64_list(1, v["doubles"])
    items = s.init_struct_list(2, len(v["indexes"]), 1, 1)
    for item, elem in zip(items, v["indexes"], strict=True):
        _data_point_value_codec.write(item, elem, caps)


def _read_data_point(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "blobs": [_data_point_value_codec.read(item, caps) for item in s.get_struct_list(0, 1, 1)],
        "doubles": s.get_f64_list(1),
        "indexes": [_data_point_value_codec.read(item, caps) for item in s.get_struct_list(2, 1, 1)],
    }


_data_point_codec = _Codec(0, 3, _write_data_point, _read_data_point)
"""Wire codec for ``DataPoint`` (0 data words, 3 pointers)."""


def _write_data_point_value(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "null":
        s.set_u16(0, 0)
    elif kind == "text":
        s.set_u16(0, 1)
        s.set_text(0, v["value"])
    elif kind == "bytes":
        s.set_u16(0, 2)
        s.set_data(0, v["value"])
    else:
        raise ValueError(f"unknown DataPointValue union member: {kind}")


def _read_data_point_value(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "null"}
    elif disc == 1:
        return {"kind": "text", "value": s.get_text(0)}
    elif disc == 2:
        return {"kind": "bytes", "value": s.get_data(0)}
    raise ValueError(f"unknown DataPointValue union member: {disc}")


_data_point_value_codec = _Codec(1, 1, _write_data_point_value, _read_data_point_value)
"""Wire codec for ``DataPointValue`` (1 data words, 1 pointers)."""


def _write_data_points_written(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["accepted"])


def _read_data_points_written(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "accepted": s.get_u32(0),
    }


_data_points_written_codec = _Codec(1, 0, _write_data_points_written, _read_data_points_written)
"""Wire codec for ``DataPointsWritten`` (1 data words, 0 pointers)."""


def _write_write_data_points_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _data_points_written_codec.write(s.init_struct(0, 1, 0), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown WriteDataPointsReply union member: {kind}")


def _read_write_data_points_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _data_points_written_codec.read(s.get_struct(0, 1, 0), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown WriteDataPointsReply union member: {disc}")


_write_data_points_reply_codec = _Codec(1, 1, _write_write_data_points_reply, _read_write_data_points_reply)
"""Wire codec for ``WriteDataPointsReply`` (1 data words, 1 pointers)."""


def _write_ai_model(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["modelId"])
    s.set_u16(0, _ord(A.AI_TASKS, v["task"], "AiTask"))
    s.set_text(1, v["revision"])
    if v.get("dimensions") is not None:
        s.set_u32(1, v["dimensions"])
    if v.get("maxTokens") is not None:
        s.set_u32(2, v["maxTokens"])
    s.set_text_list(2, v["languages"])
    if v.get("maxAudioMs") is not None:
        s.set_u32(3, v["maxAudioMs"])
    s.set_bool(16, v["wordTimes"])


def _read_ai_model(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "modelId": s.get_text(0),
        "task": _from_ord(A.AI_TASKS, s.get_u16(0), "AiTask"),
        "revision": s.get_text(1),
        "languages": s.get_text_list(2),
        "wordTimes": s.get_bool(16),
    }
    dimensions = s.get_u32(1)
    if not (dimensions == 0):
        out["dimensions"] = dimensions
    max_tokens = s.get_u32(2)
    if not (max_tokens == 0):
        out["maxTokens"] = max_tokens
    max_audio_ms = s.get_u32(3)
    if not (max_audio_ms == 0):
        out["maxAudioMs"] = max_audio_ms
    return out


_ai_model_codec = _Codec(2, 3, _write_ai_model, _read_ai_model)
"""Wire codec for ``AiModel`` (2 data words, 3 pointers)."""


def _write_ai_model_list(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["models"]), 2, 3)
    for item, elem in zip(items, v["models"], strict=True):
        _ai_model_codec.write(item, elem, caps)


def _read_ai_model_list(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "models": [_ai_model_codec.read(item, caps) for item in s.get_struct_list(0, 2, 3)],
    }


_ai_model_list_codec = _Codec(0, 1, _write_ai_model_list, _read_ai_model_list)
"""Wire codec for ``AiModelList`` (0 data words, 1 pointers)."""


def _write_ai_models_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _ai_model_list_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown AiModelsReply union member: {kind}")


def _read_ai_models_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _ai_model_list_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown AiModelsReply union member: {disc}")


_ai_models_reply_codec = _Codec(1, 1, _write_ai_models_reply, _read_ai_models_reply)
"""Wire codec for ``AiModelsReply`` (1 data words, 1 pointers)."""


def _write_ai_embed_text(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["text"])
    s.set_u16(0, _ord(A.AI_TEXT_ROLES, v["role"], "AiTextRole"))


def _read_ai_embed_text(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "text": s.get_text(0),
        "role": _from_ord(A.AI_TEXT_ROLES, s.get_u16(0), "AiTextRole"),
    }


_ai_embed_text_codec = _Codec(1, 1, _write_ai_embed_text, _read_ai_embed_text)
"""Wire codec for ``AiEmbedText`` (1 data words, 1 pointers)."""


def _write_ai_text_embeddings_input(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["texts"]), 1, 1)
    for item, elem in zip(items, v["texts"], strict=True):
        _ai_embed_text_codec.write(item, elem, caps)


def _read_ai_text_embeddings_input(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "texts": [_ai_embed_text_codec.read(item, caps) for item in s.get_struct_list(0, 1, 1)],
    }


_ai_text_embeddings_input_codec = _Codec(0, 1, _write_ai_text_embeddings_input, _read_ai_text_embeddings_input)
"""Wire codec for ``AiTextEmbeddingsInput`` (0 data words, 1 pointers)."""


def _write_ai_text_embeddings_output(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["dimensions"])
    s.set_data(0, v["vectors"])
    s.set_text(1, v["revision"])
    s.set_u32_list(2, v["fallbacks"])


def _read_ai_text_embeddings_output(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "dimensions": s.get_u32(0),
        "vectors": s.get_data(0),
        "revision": s.get_text(1),
        "fallbacks": s.get_u32_list(2),
    }


_ai_text_embeddings_output_codec = _Codec(1, 3, _write_ai_text_embeddings_output, _read_ai_text_embeddings_output)
"""Wire codec for ``AiTextEmbeddingsOutput`` (1 data words, 3 pointers)."""


def _write_ai_speech_to_text_input(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_data(0, v["audio"])
    if v.get("language") is not None:
        s.set_text(1, v["language"])
    s.set_text_list(2, v["hints"])


def _read_ai_speech_to_text_input(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "audio": s.get_data(0),
        "hints": s.get_text_list(2),
    }
    language = s.get_text(1)
    if not (language == ""):
        out["language"] = language
    return out


_ai_speech_to_text_input_codec = _Codec(0, 3, _write_ai_speech_to_text_input, _read_ai_speech_to_text_input)
"""Wire codec for ``AiSpeechToTextInput`` (0 data words, 3 pointers)."""


def _write_ai_speech_word(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["text"])
    s.set_u32(0, v["startMs"])
    s.set_u32(1, v["endMs"])


def _read_ai_speech_word(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "text": s.get_text(0),
        "startMs": s.get_u32(0),
        "endMs": s.get_u32(1),
    }


_ai_speech_word_codec = _Codec(1, 1, _write_ai_speech_word, _read_ai_speech_word)
"""Wire codec for ``AiSpeechWord`` (1 data words, 1 pointers)."""


def _write_ai_speech_to_text_output(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["text"])
    items = s.init_struct_list(1, len(v["words"]), 1, 1)
    for item, elem in zip(items, v["words"], strict=True):
        _ai_speech_word_codec.write(item, elem, caps)
    if v.get("language") is not None:
        s.set_text(2, v["language"])
    s.set_text(3, v["revision"])
    if v.get("confidence") is not None:
        s.set_u32(0, v["confidence"])


def _read_ai_speech_to_text_output(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "text": s.get_text(0),
        "words": [_ai_speech_word_codec.read(item, caps) for item in s.get_struct_list(1, 1, 1)],
        "revision": s.get_text(3),
    }
    language = s.get_text(2)
    if not (language == ""):
        out["language"] = language
    confidence = s.get_u32(0)
    if not (confidence == 0):
        out["confidence"] = confidence
    return out


_ai_speech_to_text_output_codec = _Codec(1, 4, _write_ai_speech_to_text_output, _read_ai_speech_to_text_output)
"""Wire codec for ``AiSpeechToTextOutput`` (1 data words, 4 pointers)."""


def _write_ai_input(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("textEmbeddings") is not None:
        _ai_text_embeddings_input_codec.write(s.init_struct(0, 0, 1), v["textEmbeddings"], caps)
    if v.get("speechToText") is not None:
        _ai_speech_to_text_input_codec.write(s.init_struct(1, 0, 3), v["speechToText"], caps)


def _read_ai_input(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "textEmbeddings": _ai_text_embeddings_input_codec.read(s.get_struct(0, 0, 1), caps),
        "speechToText": _ai_speech_to_text_input_codec.read(s.get_struct(1, 0, 3), caps),
    }


_ai_input_codec = _Codec(0, 2, _write_ai_input, _read_ai_input)
"""Wire codec for ``AiInput`` (0 data words, 2 pointers)."""


def _write_ai_output(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("textEmbeddings") is not None:
        _ai_text_embeddings_output_codec.write(s.init_struct(0, 1, 3), v["textEmbeddings"], caps)
    if v.get("speechToText") is not None:
        _ai_speech_to_text_output_codec.write(s.init_struct(1, 1, 4), v["speechToText"], caps)


def _read_ai_output(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "textEmbeddings": _ai_text_embeddings_output_codec.read(s.get_struct(0, 1, 3), caps),
        "speechToText": _ai_speech_to_text_output_codec.read(s.get_struct(1, 1, 4), caps),
    }


_ai_output_codec = _Codec(0, 2, _write_ai_output, _read_ai_output)
"""Wire codec for ``AiOutput`` (0 data words, 2 pointers)."""


def _write_ai_run_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["model"])
    if v.get("input") is not None:
        _ai_input_codec.write(s.init_struct(1, 0, 2), v["input"], caps)


def _read_ai_run_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "model": s.get_text(0),
        "input": _ai_input_codec.read(s.get_struct(1, 0, 2), caps),
    }


_ai_run_params_codec = _Codec(0, 2, _write_ai_run_params, _read_ai_run_params)
"""Wire codec for ``AiRunParams`` (0 data words, 2 pointers)."""


def _write_ai_run_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("output") is not None:
        _ai_output_codec.write(s.init_struct(0, 0, 2), v["output"], caps)
    if v.get("model") is not None:
        s.set_text(1, v["model"])


def _read_ai_run_ok(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "output": _ai_output_codec.read(s.get_struct(0, 0, 2), caps),
    }
    model = s.get_text(1)
    if not (model == ""):
        out["model"] = model
    return out


_ai_run_ok_codec = _Codec(0, 2, _write_ai_run_ok, _read_ai_run_ok)
"""Wire codec for ``AiRunOk`` (0 data words, 2 pointers)."""


def _write_ai_run_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _ai_run_ok_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown AiRunReply union member: {kind}")


def _read_ai_run_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _ai_run_ok_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown AiRunReply union member: {disc}")


_ai_run_reply_codec = _Codec(1, 1, _write_ai_run_reply, _read_ai_run_reply)
"""Wire codec for ``AiRunReply`` (1 data words, 1 pointers)."""


def _write_book_ref(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("workId") is not None:
        s.set_text(0, v["workId"])
    if v.get("editionId") is not None:
        s.set_text(1, v["editionId"])
    if v.get("productId") is not None:
        s.set_text(2, v["productId"])
    if v.get("pluginKey") is not None:
        s.set_text(3, v["pluginKey"])
    if v.get("asin") is not None:
        s.set_text(4, v["asin"])
    if v.get("isbn") is not None:
        s.set_text(5, v["isbn"])


def _read_book_ref(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    work_id = s.get_text(0)
    if not (work_id == ""):
        out["workId"] = work_id
    edition_id = s.get_text(1)
    if not (edition_id == ""):
        out["editionId"] = edition_id
    product_id = s.get_text(2)
    if not (product_id == ""):
        out["productId"] = product_id
    plugin_key = s.get_text(3)
    if not (plugin_key == ""):
        out["pluginKey"] = plugin_key
    asin = s.get_text(4)
    if not (asin == ""):
        out["asin"] = asin
    isbn = s.get_text(5)
    if not (isbn == ""):
        out["isbn"] = isbn
    return out


_book_ref_codec = _Codec(0, 6, _write_book_ref, _read_book_ref)
"""Wire codec for ``BookRef`` (0 data words, 6 pointers)."""


def _write_wish_add(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("book") is not None:
        _book_ref_codec.write(s.init_struct(0, 0, 6), v["book"], caps)
    if v.get("title") is not None:
        s.set_text(1, v["title"])
    if v.get("authors") is not None:
        s.set_text(2, v["authors"])


def _read_wish_add(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "book": _book_ref_codec.read(s.get_struct(0, 0, 6), caps),
    }
    title = s.get_text(1)
    if not (title == ""):
        out["title"] = title
    authors = s.get_text(2)
    if not (authors == ""):
        out["authors"] = authors
    return out


_wish_add_codec = _Codec(0, 3, _write_wish_add, _read_wish_add)
"""Wire codec for ``WishAdd`` (0 data words, 3 pointers)."""


def _write_activity_follow_ref(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.ACTIVITY_FOLLOW_KINDS, v["kind"], "ActivityFollowKind"))
    s.set_text(0, v["id"])


def _read_activity_follow_ref(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "kind": _from_ord(A.ACTIVITY_FOLLOW_KINDS, s.get_u16(0), "ActivityFollowKind"),
        "id": s.get_text(0),
    }


_activity_follow_ref_codec = _Codec(1, 1, _write_activity_follow_ref, _read_activity_follow_ref)
"""Wire codec for ``ActivityFollowRef`` (1 data words, 1 pointers)."""


def _write_position_set(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("book") is not None:
        _book_ref_codec.write(s.init_struct(0, 0, 6), v["book"], caps)
    s.set_u64(0, v["positionMs"])
    if v.get("changedAtUnixMs") is not None:
        s.set_u64(1, v["changedAtUnixMs"])


def _read_position_set(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "book": _book_ref_codec.read(s.get_struct(0, 0, 6), caps),
        "positionMs": s.get_u64(0),
    }
    changed_at_unix_ms = s.get_u64(1)
    if not (changed_at_unix_ms == 0):
        out["changedAtUnixMs"] = changed_at_unix_ms
    return out


_position_set_codec = _Codec(2, 1, _write_position_set, _read_position_set)
"""Wire codec for ``PositionSet`` (2 data words, 1 pointers)."""


def _write_finished_set(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("book") is not None:
        _book_ref_codec.write(s.init_struct(0, 0, 6), v["book"], caps)
    s.set_bool(0, v["finished"])
    if v.get("changedAtUnixMs") is not None:
        s.set_u64(1, v["changedAtUnixMs"])


def _read_finished_set(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "book": _book_ref_codec.read(s.get_struct(0, 0, 6), caps),
        "finished": s.get_bool(0),
    }
    changed_at_unix_ms = s.get_u64(1)
    if not (changed_at_unix_ms == 0):
        out["changedAtUnixMs"] = changed_at_unix_ms
    return out


_finished_set_codec = _Codec(2, 1, _write_finished_set, _read_finished_set)
"""Wire codec for ``FinishedSet`` (2 data words, 1 pointers)."""


def _write_reading_status_set(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("book") is not None:
        _book_ref_codec.write(s.init_struct(0, 0, 6), v["book"], caps)
    s.set_u16(0, _ord(A.READING_STATUSS, v["status"], "ReadingStatus"))
    if v.get("startedOn") is not None:
        s.set_text(1, v["startedOn"])
    if v.get("finishedOn") is not None:
        s.set_text(2, v["finishedOn"])
    if v.get("changedAtUnixMs") is not None:
        s.set_u64(1, v["changedAtUnixMs"])


def _read_reading_status_set(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "book": _book_ref_codec.read(s.get_struct(0, 0, 6), caps),
        "status": _from_ord(A.READING_STATUSS, s.get_u16(0), "ReadingStatus"),
    }
    started_on = s.get_text(1)
    if not (started_on == ""):
        out["startedOn"] = started_on
    finished_on = s.get_text(2)
    if not (finished_on == ""):
        out["finishedOn"] = finished_on
    changed_at_unix_ms = s.get_u64(1)
    if not (changed_at_unix_ms == 0):
        out["changedAtUnixMs"] = changed_at_unix_ms
    return out


_reading_status_set_codec = _Codec(2, 3, _write_reading_status_set, _read_reading_status_set)
"""Wire codec for ``ReadingStatusSet`` (2 data words, 3 pointers)."""


def _write_rating_set(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("book") is not None:
        _book_ref_codec.write(s.init_struct(0, 0, 6), v["book"], caps)
    if v.get("overall") is not None:
        s.set_f64(0, v["overall"])
    if v.get("performance") is not None:
        s.set_f64(1, v["performance"])
    if v.get("story") is not None:
        s.set_f64(2, v["story"])
    if v.get("changedAtUnixMs") is not None:
        s.set_u64(3, v["changedAtUnixMs"])


def _read_rating_set(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "book": _book_ref_codec.read(s.get_struct(0, 0, 6), caps),
    }
    overall = s.get_f64(0)
    if not (overall == 0):
        out["overall"] = overall
    performance = s.get_f64(1)
    if not (performance == 0):
        out["performance"] = performance
    story = s.get_f64(2)
    if not (story == 0):
        out["story"] = story
    changed_at_unix_ms = s.get_u64(3)
    if not (changed_at_unix_ms == 0):
        out["changedAtUnixMs"] = changed_at_unix_ms
    return out


_rating_set_codec = _Codec(4, 1, _write_rating_set, _read_rating_set)
"""Wire codec for ``RatingSet`` (4 data words, 1 pointers)."""


def _write_review_set(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("book") is not None:
        _book_ref_codec.write(s.init_struct(0, 0, 6), v["book"], caps)
    if v.get("title") is not None:
        s.set_text(1, v["title"])
    s.set_text(2, v["text"])
    if v.get("changedAtUnixMs") is not None:
        s.set_u64(0, v["changedAtUnixMs"])


def _read_review_set(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "book": _book_ref_codec.read(s.get_struct(0, 0, 6), caps),
        "text": s.get_text(2),
    }
    title = s.get_text(1)
    if not (title == ""):
        out["title"] = title
    changed_at_unix_ms = s.get_u64(0)
    if not (changed_at_unix_ms == 0):
        out["changedAtUnixMs"] = changed_at_unix_ms
    return out


_review_set_codec = _Codec(1, 3, _write_review_set, _read_review_set)
"""Wire codec for ``ReviewSet`` (1 data words, 3 pointers)."""


def _write_activity_remove(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("book") is not None:
        _book_ref_codec.write(s.init_struct(0, 0, 6), v["book"], caps)
    if v.get("changedAtUnixMs") is not None:
        s.set_u64(0, v["changedAtUnixMs"])


def _read_activity_remove(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "book": _book_ref_codec.read(s.get_struct(0, 0, 6), caps),
    }
    changed_at_unix_ms = s.get_u64(0)
    if not (changed_at_unix_ms == 0):
        out["changedAtUnixMs"] = changed_at_unix_ms
    return out


_activity_remove_codec = _Codec(1, 1, _write_activity_remove, _read_activity_remove)
"""Wire codec for ``ActivityRemove`` (1 data words, 1 pointers)."""


def _write_activity_change(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "addWish":
        s.set_u16(0, 0)
        _wish_add_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    elif kind == "removeWish":
        s.set_u16(0, 1)
        _book_ref_codec.write(s.init_struct(0, 0, 6), v["value"], caps)
    elif kind == "addFollow":
        s.set_u16(0, 2)
        _activity_follow_ref_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "removeFollow":
        s.set_u16(0, 3)
        _activity_follow_ref_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "setPosition":
        s.set_u16(0, 4)
        _position_set_codec.write(s.init_struct(0, 2, 1), v["value"], caps)
    elif kind == "setFinished":
        s.set_u16(0, 5)
        _finished_set_codec.write(s.init_struct(0, 2, 1), v["value"], caps)
    elif kind == "setReadingStatus":
        s.set_u16(0, 6)
        _reading_status_set_codec.write(s.init_struct(0, 2, 3), v["value"], caps)
    elif kind == "setRating":
        s.set_u16(0, 7)
        _rating_set_codec.write(s.init_struct(0, 4, 1), v["value"], caps)
    elif kind == "removeRating":
        s.set_u16(0, 8)
        _activity_remove_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "setReview":
        s.set_u16(0, 9)
        _review_set_codec.write(s.init_struct(0, 1, 3), v["value"], caps)
    elif kind == "removeReview":
        s.set_u16(0, 10)
        _activity_remove_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    else:
        raise ValueError(f"unknown ActivityChange union member: {kind}")


def _read_activity_change(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "addWish", "value": _wish_add_codec.read(s.get_struct(0, 0, 3), caps)}
    elif disc == 1:
        return {"kind": "removeWish", "value": _book_ref_codec.read(s.get_struct(0, 0, 6), caps)}
    elif disc == 2:
        return {"kind": "addFollow", "value": _activity_follow_ref_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 3:
        return {"kind": "removeFollow", "value": _activity_follow_ref_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 4:
        return {"kind": "setPosition", "value": _position_set_codec.read(s.get_struct(0, 2, 1), caps)}
    elif disc == 5:
        return {"kind": "setFinished", "value": _finished_set_codec.read(s.get_struct(0, 2, 1), caps)}
    elif disc == 6:
        return {"kind": "setReadingStatus", "value": _reading_status_set_codec.read(s.get_struct(0, 2, 3), caps)}
    elif disc == 7:
        return {"kind": "setRating", "value": _rating_set_codec.read(s.get_struct(0, 4, 1), caps)}
    elif disc == 8:
        return {"kind": "removeRating", "value": _activity_remove_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 9:
        return {"kind": "setReview", "value": _review_set_codec.read(s.get_struct(0, 1, 3), caps)}
    elif disc == 10:
        return {"kind": "removeReview", "value": _activity_remove_codec.read(s.get_struct(0, 1, 1), caps)}
    raise ValueError(f"unknown ActivityChange union member: {disc}")


_activity_change_codec = _Codec(1, 1, _write_activity_change, _read_activity_change)
"""Wire codec for ``ActivityChange`` (1 data words, 1 pointers)."""


def _write_activity_edit(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["patronId"])
    if v.get("change") is not None:
        _activity_change_codec.write(s.init_struct(1, 1, 1), v["change"], caps)


def _read_activity_edit(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "patronId": s.get_text(0),
        "change": _activity_change_codec.read(s.get_struct(1, 1, 1), caps),
    }


_activity_edit_codec = _Codec(0, 2, _write_activity_edit, _read_activity_edit)
"""Wire codec for ``ActivityEdit`` (0 data words, 2 pointers)."""


def _write_activity_changed(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.ACTIVITY_OUTCOMES, v["outcome"], "ActivityOutcome"))


def _read_activity_changed(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "outcome": _from_ord(A.ACTIVITY_OUTCOMES, s.get_u16(0), "ActivityOutcome"),
    }


_activity_changed_codec = _Codec(1, 0, _write_activity_changed, _read_activity_changed)
"""Wire codec for ``ActivityChanged`` (1 data words, 0 pointers)."""


def _write_activity_change_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _activity_changed_codec.write(s.init_struct(0, 1, 0), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ActivityChangeReply union member: {kind}")


def _read_activity_change_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _activity_changed_codec.read(s.get_struct(0, 1, 0), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ActivityChangeReply union member: {disc}")


_activity_change_reply_codec = _Codec(1, 1, _write_activity_change_reply, _read_activity_change_reply)
"""Wire codec for ``ActivityChangeReply`` (1 data words, 1 pointers)."""


def _write_activity_query(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.ACTIVITY_KINDS, v["kind"], "ActivityKind"))
    if v.get("patronId") is not None:
        s.set_text(0, v["patronId"])
    if v.get("workId") is not None:
        s.set_text(1, v["workId"])
    if v.get("cursor") is not None:
        s.set_text(2, v["cursor"])
    if v.get("limit") is not None:
        s.set_u32(1, v["limit"])


def _read_activity_query(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "kind": _from_ord(A.ACTIVITY_KINDS, s.get_u16(0), "ActivityKind"),
    }
    patron_id = s.get_text(0)
    if not (patron_id == ""):
        out["patronId"] = patron_id
    work_id = s.get_text(1)
    if not (work_id == ""):
        out["workId"] = work_id
    cursor = s.get_text(2)
    if not (cursor == ""):
        out["cursor"] = cursor
    limit = s.get_u32(1)
    if not (limit == 0):
        out["limit"] = limit
    return out


_activity_query_codec = _Codec(1, 3, _write_activity_query, _read_activity_query)
"""Wire codec for ``ActivityQuery`` (1 data words, 3 pointers)."""


def _write_wish_entry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("patronId") is not None:
        s.set_text(0, v["patronId"])
    s.set_text(1, v["workId"])
    if v.get("editionId") is not None:
        s.set_text(2, v["editionId"])
    s.set_text(3, v["title"])
    if v.get("authors") is not None:
        s.set_text(4, v["authors"])
    if v.get("asin") is not None:
        s.set_text(5, v["asin"])
    if v.get("isbn") is not None:
        s.set_text(6, v["isbn"])
    s.set_u64(0, v["createdAtUnixMs"])


def _read_wish_entry(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "workId": s.get_text(1),
        "title": s.get_text(3),
        "createdAtUnixMs": s.get_u64(0),
    }
    patron_id = s.get_text(0)
    if not (patron_id == ""):
        out["patronId"] = patron_id
    edition_id = s.get_text(2)
    if not (edition_id == ""):
        out["editionId"] = edition_id
    authors = s.get_text(4)
    if not (authors == ""):
        out["authors"] = authors
    asin = s.get_text(5)
    if not (asin == ""):
        out["asin"] = asin
    isbn = s.get_text(6)
    if not (isbn == ""):
        out["isbn"] = isbn
    return out


_wish_entry_codec = _Codec(1, 7, _write_wish_entry, _read_wish_entry)
"""Wire codec for ``WishEntry`` (1 data words, 7 pointers)."""


def _write_follow_entry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("patronId") is not None:
        s.set_text(0, v["patronId"])
    if v.get("follow") is not None:
        _activity_follow_ref_codec.write(s.init_struct(1, 1, 1), v["follow"], caps)
    s.set_text(2, v["name"])
    s.set_u64(0, v["createdAtUnixMs"])


def _read_follow_entry(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "follow": _activity_follow_ref_codec.read(s.get_struct(1, 1, 1), caps),
        "name": s.get_text(2),
        "createdAtUnixMs": s.get_u64(0),
    }
    patron_id = s.get_text(0)
    if not (patron_id == ""):
        out["patronId"] = patron_id
    return out


_follow_entry_codec = _Codec(1, 3, _write_follow_entry, _read_follow_entry)
"""Wire codec for ``FollowEntry`` (1 data words, 3 pointers)."""


def _write_progress_entry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("patronId") is not None:
        s.set_text(0, v["patronId"])
    if v.get("workId") is not None:
        s.set_text(1, v["workId"])
    s.set_text(2, v["editionId"])
    s.set_u64(0, v["positionMs"])
    if v.get("durationMs") is not None:
        s.set_u64(1, v["durationMs"])
    s.set_bool(128, v["finished"])
    s.set_u64(3, v["changedAtUnixMs"])


def _read_progress_entry(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "editionId": s.get_text(2),
        "positionMs": s.get_u64(0),
        "finished": s.get_bool(128),
        "changedAtUnixMs": s.get_u64(3),
    }
    patron_id = s.get_text(0)
    if not (patron_id == ""):
        out["patronId"] = patron_id
    work_id = s.get_text(1)
    if not (work_id == ""):
        out["workId"] = work_id
    duration_ms = s.get_u64(1)
    if not (duration_ms == 0):
        out["durationMs"] = duration_ms
    return out


_progress_entry_codec = _Codec(4, 3, _write_progress_entry, _read_progress_entry)
"""Wire codec for ``ProgressEntry`` (4 data words, 3 pointers)."""


def _write_reading_status_entry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("patronId") is not None:
        s.set_text(0, v["patronId"])
    s.set_text(1, v["workId"])
    s.set_u16(0, _ord(A.READING_STATUSS, v["status"], "ReadingStatus"))
    s.set_bool(16, v["finished"])
    if v.get("startedOn") is not None:
        s.set_text(2, v["startedOn"])
    if v.get("finishedOn") is not None:
        s.set_text(3, v["finishedOn"])
    s.set_u64(1, v["changedAtUnixMs"])


def _read_reading_status_entry(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "workId": s.get_text(1),
        "status": _from_ord(A.READING_STATUSS, s.get_u16(0), "ReadingStatus"),
        "finished": s.get_bool(16),
        "changedAtUnixMs": s.get_u64(1),
    }
    patron_id = s.get_text(0)
    if not (patron_id == ""):
        out["patronId"] = patron_id
    started_on = s.get_text(2)
    if not (started_on == ""):
        out["startedOn"] = started_on
    finished_on = s.get_text(3)
    if not (finished_on == ""):
        out["finishedOn"] = finished_on
    return out


_reading_status_entry_codec = _Codec(2, 4, _write_reading_status_entry, _read_reading_status_entry)
"""Wire codec for ``ReadingStatusEntry`` (2 data words, 4 pointers)."""


def _write_rating_entry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("patronId") is not None:
        s.set_text(0, v["patronId"])
    s.set_text(1, v["workId"])
    if v.get("overall") is not None:
        s.set_f64(0, v["overall"])
    if v.get("performance") is not None:
        s.set_f64(1, v["performance"])
    if v.get("story") is not None:
        s.set_f64(2, v["story"])
    s.set_u64(3, v["changedAtUnixMs"])


def _read_rating_entry(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "workId": s.get_text(1),
        "changedAtUnixMs": s.get_u64(3),
    }
    patron_id = s.get_text(0)
    if not (patron_id == ""):
        out["patronId"] = patron_id
    overall = s.get_f64(0)
    if not (overall == 0):
        out["overall"] = overall
    performance = s.get_f64(1)
    if not (performance == 0):
        out["performance"] = performance
    story = s.get_f64(2)
    if not (story == 0):
        out["story"] = story
    return out


_rating_entry_codec = _Codec(4, 2, _write_rating_entry, _read_rating_entry)
"""Wire codec for ``RatingEntry`` (4 data words, 2 pointers)."""


def _write_review_entry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("patronId") is not None:
        s.set_text(0, v["patronId"])
    s.set_text(1, v["workId"])
    s.set_u64(0, v["changedAtUnixMs"])


def _read_review_entry(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "workId": s.get_text(1),
        "changedAtUnixMs": s.get_u64(0),
    }
    patron_id = s.get_text(0)
    if not (patron_id == ""):
        out["patronId"] = patron_id
    return out


_review_entry_codec = _Codec(1, 2, _write_review_entry, _read_review_entry)
"""Wire codec for ``ReviewEntry`` (1 data words, 2 pointers)."""


def _write_activity_entry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "wish":
        s.set_u16(0, 0)
        _wish_entry_codec.write(s.init_struct(0, 1, 7), v["value"], caps)
    elif kind == "follow":
        s.set_u16(0, 1)
        _follow_entry_codec.write(s.init_struct(0, 1, 3), v["value"], caps)
    elif kind == "progress":
        s.set_u16(0, 2)
        _progress_entry_codec.write(s.init_struct(0, 4, 3), v["value"], caps)
    elif kind == "readingStatus":
        s.set_u16(0, 3)
        _reading_status_entry_codec.write(s.init_struct(0, 2, 4), v["value"], caps)
    elif kind == "rating":
        s.set_u16(0, 4)
        _rating_entry_codec.write(s.init_struct(0, 4, 2), v["value"], caps)
    elif kind == "review":
        s.set_u16(0, 5)
        _review_entry_codec.write(s.init_struct(0, 1, 2), v["value"], caps)
    else:
        raise ValueError(f"unknown ActivityEntry union member: {kind}")


def _read_activity_entry(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "wish", "value": _wish_entry_codec.read(s.get_struct(0, 1, 7), caps)}
    elif disc == 1:
        return {"kind": "follow", "value": _follow_entry_codec.read(s.get_struct(0, 1, 3), caps)}
    elif disc == 2:
        return {"kind": "progress", "value": _progress_entry_codec.read(s.get_struct(0, 4, 3), caps)}
    elif disc == 3:
        return {"kind": "readingStatus", "value": _reading_status_entry_codec.read(s.get_struct(0, 2, 4), caps)}
    elif disc == 4:
        return {"kind": "rating", "value": _rating_entry_codec.read(s.get_struct(0, 4, 2), caps)}
    elif disc == 5:
        return {"kind": "review", "value": _review_entry_codec.read(s.get_struct(0, 1, 2), caps)}
    raise ValueError(f"unknown ActivityEntry union member: {disc}")


_activity_entry_codec = _Codec(1, 1, _write_activity_entry, _read_activity_entry)
"""Wire codec for ``ActivityEntry`` (1 data words, 1 pointers)."""


def _write_activity_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["entries"]), 1, 1)
    for item, elem in zip(items, v["entries"], strict=True):
        _activity_entry_codec.write(item, elem, caps)
    if v.get("cursor") is not None:
        s.set_text(1, v["cursor"])


def _read_activity_page(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "entries": [_activity_entry_codec.read(item, caps) for item in s.get_struct_list(0, 1, 1)],
    }
    cursor = s.get_text(1)
    if not (cursor == ""):
        out["cursor"] = cursor
    return out


_activity_page_codec = _Codec(0, 2, _write_activity_page, _read_activity_page)
"""Wire codec for ``ActivityPage`` (0 data words, 2 pointers)."""


def _write_activity_list_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _activity_page_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ActivityListReply union member: {kind}")


def _read_activity_list_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _activity_page_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ActivityListReply union member: {disc}")


_activity_list_reply_codec = _Codec(1, 1, _write_activity_list_reply, _read_activity_list_reply)
"""Wire codec for ``ActivityListReply`` (1 data words, 1 pointers)."""


def _write_patron_list_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("cursor") is not None:
        s.set_text(0, v["cursor"])
    if v.get("limit") is not None:
        s.set_u32(0, v["limit"])


def _read_patron_list_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    cursor = s.get_text(0)
    if not (cursor == ""):
        out["cursor"] = cursor
    limit = s.get_u32(0)
    if not (limit == 0):
        out["limit"] = limit
    return out


_patron_list_params_codec = _Codec(1, 1, _write_patron_list_params, _read_patron_list_params)
"""Wire codec for ``PatronListParams`` (1 data words, 1 pointers)."""


def _write_patron_entry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["patronId"])
    s.set_text(1, v["name"])


def _read_patron_entry(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "patronId": s.get_text(0),
        "name": s.get_text(1),
    }


_patron_entry_codec = _Codec(0, 2, _write_patron_entry, _read_patron_entry)
"""Wire codec for ``PatronEntry`` (0 data words, 2 pointers)."""


def _write_patron_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["patrons"]), 0, 2)
    for item, elem in zip(items, v["patrons"], strict=True):
        _patron_entry_codec.write(item, elem, caps)
    if v.get("cursor") is not None:
        s.set_text(1, v["cursor"])


def _read_patron_page(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "patrons": [_patron_entry_codec.read(item, caps) for item in s.get_struct_list(0, 0, 2)],
    }
    cursor = s.get_text(1)
    if not (cursor == ""):
        out["cursor"] = cursor
    return out


_patron_page_codec = _Codec(0, 2, _write_patron_page, _read_patron_page)
"""Wire codec for ``PatronPage`` (0 data words, 2 pointers)."""


def _write_patron_list_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _patron_page_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown PatronListReply union member: {kind}")


def _read_patron_list_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _patron_page_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown PatronListReply union member: {disc}")


_patron_list_reply_codec = _Codec(1, 1, _write_patron_list_reply, _read_patron_list_reply)
"""Wire codec for ``PatronListReply`` (1 data words, 1 pointers)."""


def _write_patron_link_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["externalId"])
    s.set_text(1, v["label"])


def _read_patron_link_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "externalId": s.get_text(0),
        "label": s.get_text(1),
    }


_patron_link_params_codec = _Codec(0, 2, _write_patron_link_params, _read_patron_link_params)
"""Wire codec for ``PatronLinkParams`` (0 data words, 2 pointers)."""


def _write_patron_link_url(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["url"])
    s.set_u64(0, v["expiresAtUnixMs"])


def _read_patron_link_url(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "url": s.get_text(0),
        "expiresAtUnixMs": s.get_u64(0),
    }


_patron_link_url_codec = _Codec(1, 1, _write_patron_link_url, _read_patron_link_url)
"""Wire codec for ``PatronLinkUrl`` (1 data words, 1 pointers)."""


def _write_patron_link_url_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _patron_link_url_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown PatronLinkUrlReply union member: {kind}")


def _read_patron_link_url_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _patron_link_url_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown PatronLinkUrlReply union member: {disc}")


_patron_link_url_reply_codec = _Codec(1, 1, _write_patron_link_url_reply, _read_patron_link_url_reply)
"""Wire codec for ``PatronLinkUrlReply`` (1 data words, 1 pointers)."""


def _write_patron_linked(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("patronId") is not None:
        s.set_text(0, v["patronId"])


def _read_patron_linked(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    patron_id = s.get_text(0)
    if not (patron_id == ""):
        out["patronId"] = patron_id
    return out


_patron_linked_codec = _Codec(0, 1, _write_patron_linked, _read_patron_linked)
"""Wire codec for ``PatronLinked`` (0 data words, 1 pointers)."""


def _write_patron_linked_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _patron_linked_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown PatronLinkedReply union member: {kind}")


def _read_patron_linked_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _patron_linked_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown PatronLinkedReply union member: {disc}")


_patron_linked_reply_codec = _Codec(1, 1, _write_patron_linked_reply, _read_patron_linked_reply)
"""Wire codec for ``PatronLinkedReply`` (1 data words, 1 pointers)."""


def _write_link_code_made(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.LINK_CODE_KINDS, v["kind"], "LinkCodeKind"))
    s.set_text(0, v["codeHash"])
    s.set_u64(1, v["expiresAtUnixMs"])


def _read_link_code_made(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "kind": _from_ord(A.LINK_CODE_KINDS, s.get_u16(0), "LinkCodeKind"),
        "codeHash": s.get_text(0),
        "expiresAtUnixMs": s.get_u64(1),
    }


_link_code_made_codec = _Codec(2, 1, _write_link_code_made, _read_link_code_made)
"""Wire codec for ``LinkCodeMade`` (2 data words, 1 pointers)."""


def _write_redeem_code_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.LINK_CODE_KINDS, v["kind"], "LinkCodeKind"))
    if v.get("code") is not None:
        s.set_text(0, v["code"])
    if v.get("codeHash") is not None:
        s.set_text(1, v["codeHash"])
    if v.get("externalId") is not None:
        s.set_text(2, v["externalId"])
    if v.get("label") is not None:
        s.set_text(3, v["label"])


def _read_redeem_code_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "kind": _from_ord(A.LINK_CODE_KINDS, s.get_u16(0), "LinkCodeKind"),
    }
    code = s.get_text(0)
    if not (code == ""):
        out["code"] = code
    code_hash = s.get_text(1)
    if not (code_hash == ""):
        out["codeHash"] = code_hash
    external_id = s.get_text(2)
    if not (external_id == ""):
        out["externalId"] = external_id
    label = s.get_text(3)
    if not (label == ""):
        out["label"] = label
    return out


_redeem_code_params_codec = _Codec(1, 4, _write_redeem_code_params, _read_redeem_code_params)
"""Wire codec for ``RedeemCodeParams`` (1 data words, 4 pointers)."""


def _write_code_redeemed(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("patronId") is not None:
        s.set_text(0, v["patronId"])


def _read_code_redeemed(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    patron_id = s.get_text(0)
    if not (patron_id == ""):
        out["patronId"] = patron_id
    return out


_code_redeemed_codec = _Codec(0, 1, _write_code_redeemed, _read_code_redeemed)
"""Wire codec for ``CodeRedeemed`` (0 data words, 1 pointers)."""


def _write_redeem_code_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _code_redeemed_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown RedeemCodeReply union member: {kind}")


def _read_redeem_code_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _code_redeemed_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown RedeemCodeReply union member: {disc}")


_redeem_code_reply_codec = _Codec(1, 1, _write_redeem_code_reply, _read_redeem_code_reply)
"""Wire codec for ``RedeemCodeReply`` (1 data words, 1 pointers)."""


def _write_socket_frame(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "text":
        s.set_u16(0, 0)
        s.set_text(0, v["value"])
    elif kind == "binary":
        s.set_u16(0, 1)
        s.set_data(0, v["value"])
    else:
        raise ValueError(f"unknown SocketFrame union member: {kind}")


def _read_socket_frame(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "text", "value": s.get_text(0)}
    elif disc == 1:
        return {"kind": "binary", "value": s.get_data(0)}
    raise ValueError(f"unknown SocketFrame union member: {disc}")


_socket_frame_codec = _Codec(1, 1, _write_socket_frame, _read_socket_frame)
"""Wire codec for ``SocketFrame`` (1 data words, 1 pointers)."""


def _write_socket_header(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_text(1, v["value"])


def _read_socket_header(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "value": s.get_text(1),
    }


_socket_header_codec = _Codec(0, 2, _write_socket_header, _read_socket_header)
"""Wire codec for ``SocketHeader`` (0 data words, 2 pointers)."""


def _write_socket_auto_response(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _socket_frame_codec.write(s.init_struct(0, 1, 1), v["request"], caps)
    if v.get("response") is not None:
        _socket_frame_codec.write(s.init_struct(1, 1, 1), v["response"], caps)


def _read_socket_auto_response(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _socket_frame_codec.read(s.get_struct(0, 1, 1), caps),
        "response": _socket_frame_codec.read(s.get_struct(1, 1, 1), caps),
    }


_socket_auto_response_codec = _Codec(0, 2, _write_socket_auto_response, _read_socket_auto_response)
"""Wire codec for ``SocketAutoResponse`` (0 data words, 2 pointers)."""


def _write_socket_frame_match(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "exact":
        s.set_u16(0, 0)
        _socket_frame_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "json":
        s.set_u16(0, 1)
        s.set_text(0, v["value"])
    else:
        raise ValueError(f"unknown SocketFrameMatch union member: {kind}")


def _read_socket_frame_match(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "exact", "value": _socket_frame_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "json", "value": s.get_text(0)}
    raise ValueError(f"unknown SocketFrameMatch union member: {disc}")


_socket_frame_match_codec = _Codec(1, 1, _write_socket_frame_match, _read_socket_frame_match)
"""Wire codec for ``SocketFrameMatch`` (1 data words, 1 pointers)."""


def _write_socket_heartbeat(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("frame") is not None:
        _socket_frame_codec.write(s.init_struct(0, 1, 1), v["frame"], caps)
    s.set_u32(0, v["intervalMs"])
    items = s.init_struct_list(1, len(v["acks"]), 1, 1)
    for item, elem in zip(items, v["acks"], strict=True):
        _socket_frame_match_codec.write(item, elem, caps)
    items = s.init_struct_list(2, len(v["requests"]), 1, 1)
    for item, elem in zip(items, v["requests"], strict=True):
        _socket_frame_match_codec.write(item, elem, caps)


def _read_socket_heartbeat(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "frame": _socket_frame_codec.read(s.get_struct(0, 1, 1), caps),
        "intervalMs": s.get_u32(0),
        "acks": [_socket_frame_match_codec.read(item, caps) for item in s.get_struct_list(1, 1, 1)],
        "requests": [_socket_frame_match_codec.read(item, caps) for item in s.get_struct_list(2, 1, 1)],
    }


_socket_heartbeat_codec = _Codec(1, 3, _write_socket_heartbeat, _read_socket_heartbeat)
"""Wire codec for ``SocketHeartbeat`` (1 data words, 3 pointers)."""


def _write_socket_connect_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["url"])
    s.set_text_list(1, v["protocols"])
    items = s.init_struct_list(2, len(v["headers"]), 0, 2)
    for item, elem in zip(items, v["headers"], strict=True):
        _socket_header_codec.write(item, elem, caps)
    items = s.init_struct_list(3, len(v["autoResponses"]), 0, 2)
    for item, elem in zip(items, v["autoResponses"], strict=True):
        _socket_auto_response_codec.write(item, elem, caps)
    s.set_data(4, v["attachment"])
    s.set_data_list(5, v["trustAnchors"])
    s.set_text(6, v["serverName"])


def _read_socket_connect_request(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "url": s.get_text(0),
        "protocols": s.get_text_list(1),
        "headers": [_socket_header_codec.read(item, caps) for item in s.get_struct_list(2, 0, 2)],
        "autoResponses": [_socket_auto_response_codec.read(item, caps) for item in s.get_struct_list(3, 0, 2)],
        "attachment": s.get_data(4),
        "trustAnchors": s.get_data_list(5),
        "serverName": s.get_text(6),
    }


_socket_connect_request_codec = _Codec(0, 7, _write_socket_connect_request, _read_socket_connect_request)
"""Wire codec for ``SocketConnectRequest`` (0 data words, 7 pointers)."""


def _write_socket_info(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["socket"])
    s.set_text(1, v["url"])
    if v.get("protocol") is not None:
        s.set_text(2, v["protocol"])
    s.set_data(3, v["attachment"])


def _read_socket_info(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "socket": s.get_text(0),
        "url": s.get_text(1),
        "attachment": s.get_data(3),
    }
    protocol = s.get_text(2)
    if not (protocol == ""):
        out["protocol"] = protocol
    return out


_socket_info_codec = _Codec(0, 4, _write_socket_info, _read_socket_info)
"""Wire codec for ``SocketInfo`` (0 data words, 4 pointers)."""


def _write_socket_connect_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _socket_info_codec.write(s.init_struct(0, 0, 4), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown SocketConnectReply union member: {kind}")


def _read_socket_connect_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _socket_info_codec.read(s.get_struct(0, 0, 4), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown SocketConnectReply union member: {disc}")


_socket_connect_reply_codec = _Codec(1, 1, _write_socket_connect_reply, _read_socket_connect_reply)
"""Wire codec for ``SocketConnectReply`` (1 data words, 1 pointers)."""


def _write_socket_list(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["sockets"]), 0, 4)
    for item, elem in zip(items, v["sockets"], strict=True):
        _socket_info_codec.write(item, elem, caps)


def _read_socket_list(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "sockets": [_socket_info_codec.read(item, caps) for item in s.get_struct_list(0, 0, 4)],
    }


_socket_list_codec = _Codec(0, 1, _write_socket_list, _read_socket_list)
"""Wire codec for ``SocketList`` (0 data words, 1 pointers)."""


def _write_socket_list_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _socket_list_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown SocketListReply union member: {kind}")


def _read_socket_list_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _socket_list_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown SocketListReply union member: {disc}")


_socket_list_reply_codec = _Codec(1, 1, _write_socket_list_reply, _read_socket_list_reply)
"""Wire codec for ``SocketListReply`` (1 data words, 1 pointers)."""


def _write_socket_message_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _socket_message_ok_codec.write(s.init_struct(0, 1, 0), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown SocketMessageReply union member: {kind}")


def _read_socket_message_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _socket_message_ok_codec.read(s.get_struct(0, 1, 0), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown SocketMessageReply union member: {disc}")


_socket_message_reply_codec = _Codec(1, 1, _write_socket_message_reply, _read_socket_message_reply)
"""Wire codec for ``SocketMessageReply`` (1 data words, 1 pointers)."""


def _write_socket_message_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["pollEvents"])


def _read_socket_message_ok(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "pollEvents": s.get_bool(0),
    }


_socket_message_ok_codec = _Codec(1, 0, _write_socket_message_ok, _read_socket_message_ok)
"""Wire codec for ``SocketMessageOk`` (1 data words, 0 pointers)."""


def _write_socket_message(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["socket"])
    if v.get("frame") is not None:
        _socket_frame_codec.write(s.init_struct(1, 1, 1), v["frame"], caps)
    s.set_data(2, v["attachment"])


def _read_socket_message(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "socket": s.get_text(0),
        "frame": _socket_frame_codec.read(s.get_struct(1, 1, 1), caps),
        "attachment": s.get_data(2),
    }


_socket_message_codec = _Codec(0, 3, _write_socket_message, _read_socket_message)
"""Wire codec for ``SocketMessage`` (0 data words, 3 pointers)."""


def _write_socket_closed(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["socket"])
    s.set_u16(0, v["code"])
    if v.get("reason") is not None:
        s.set_text(1, v["reason"])
    s.set_bool(16, v["clean"])
    s.set_data(2, v["attachment"])


def _read_socket_closed(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "socket": s.get_text(0),
        "code": s.get_u16(0),
        "clean": s.get_bool(16),
        "attachment": s.get_data(2),
    }
    reason = s.get_text(1)
    if not (reason == ""):
        out["reason"] = reason
    return out


_socket_closed_codec = _Codec(1, 3, _write_socket_closed, _read_socket_closed)
"""Wire codec for ``SocketClosed`` (1 data words, 3 pointers)."""


def _write_origin_header(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_text(1, v["value"])


def _read_origin_header(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "value": s.get_text(1),
    }


_origin_header_codec = _Codec(0, 2, _write_origin_header, _read_origin_header)
"""Wire codec for ``OriginHeader`` (0 data words, 2 pointers)."""


def _write_origin_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["method"])
    s.set_text(1, v["target"])
    items = s.init_struct_list(2, len(v["headers"]), 0, 2)
    for item, elem in zip(items, v["headers"], strict=True):
        _origin_header_codec.write(item, elem, caps)
    if v.get("clientAddress") is not None:
        s.set_text(3, v["clientAddress"])


def _read_origin_request(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "method": s.get_text(0),
        "target": s.get_text(1),
        "headers": [_origin_header_codec.read(item, caps) for item in s.get_struct_list(2, 0, 2)],
    }
    client_address = s.get_text(3)
    if not (client_address == ""):
        out["clientAddress"] = client_address
    return out


_origin_request_codec = _Codec(0, 4, _write_origin_request, _read_origin_request)
"""Wire codec for ``OriginRequest`` (0 data words, 4 pointers)."""


def _write_origin_refusal(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, v["status"])
    items = s.init_struct_list(0, len(v["headers"]), 0, 2)
    for item, elem in zip(items, v["headers"], strict=True):
        _origin_header_codec.write(item, elem, caps)
    s.set_data(1, v["body"])


def _read_origin_refusal(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "status": s.get_u16(0),
        "headers": [_origin_header_codec.read(item, caps) for item in s.get_struct_list(0, 0, 2)],
        "body": s.get_data(1),
    }


_origin_refusal_codec = _Codec(1, 2, _write_origin_refusal, _read_origin_refusal)
"""Wire codec for ``OriginRefusal`` (1 data words, 2 pointers)."""


def _write_origin_connected(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "socket":
        s.set_u16(0, 0)
        _socket_info_codec.write(s.init_struct(0, 0, 4), v["value"], caps)
    elif kind == "refused":
        s.set_u16(0, 1)
        _origin_refusal_codec.write(s.init_struct(0, 1, 2), v["value"], caps)
    else:
        raise ValueError(f"unknown OriginConnected union member: {kind}")


def _read_origin_connected(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "socket", "value": _socket_info_codec.read(s.get_struct(0, 0, 4), caps)}
    elif disc == 1:
        return {"kind": "refused", "value": _origin_refusal_codec.read(s.get_struct(0, 1, 2), caps)}
    raise ValueError(f"unknown OriginConnected union member: {disc}")


_origin_connected_codec = _Codec(1, 1, _write_origin_connected, _read_origin_connected)
"""Wire codec for ``OriginConnected`` (1 data words, 1 pointers)."""


def _write_origin_connect_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _origin_connected_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown OriginConnectReply union member: {kind}")


def _read_origin_connect_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _origin_connected_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown OriginConnectReply union member: {disc}")


_origin_connect_reply_codec = _Codec(1, 1, _write_origin_connect_reply, _read_origin_connect_reply)
"""Wire codec for ``OriginConnectReply`` (1 data words, 1 pointers)."""


def _write_ingress_started(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["origin"])


def _read_ingress_started(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "origin": s.get_text(0),
    }


_ingress_started_codec = _Codec(0, 1, _write_ingress_started, _read_ingress_started)
"""Wire codec for ``IngressStarted`` (0 data words, 1 pointers)."""


def _write_ingress_start_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _ingress_started_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown IngressStartReply union member: {kind}")


def _read_ingress_start_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _ingress_started_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown IngressStartReply union member: {disc}")


_ingress_start_reply_codec = _Codec(1, 1, _write_ingress_start_reply, _read_ingress_start_reply)
"""Wire codec for ``IngressStartReply`` (1 data words, 1 pointers)."""


def _write_webhook_url(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("url") is not None:
        s.set_text(0, v["url"])


def _read_webhook_url(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    url = s.get_text(0)
    if not (url == ""):
        out["url"] = url
    return out


_webhook_url_codec = _Codec(0, 1, _write_webhook_url, _read_webhook_url)
"""Wire codec for ``WebhookUrl`` (0 data words, 1 pointers)."""


def _write_webhook_url_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _webhook_url_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown WebhookUrlReply union member: {kind}")


def _read_webhook_url_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _webhook_url_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown WebhookUrlReply union member: {disc}")


_webhook_url_reply_codec = _Codec(1, 1, _write_webhook_url_reply, _read_webhook_url_reply)
"""Wire codec for ``WebhookUrlReply`` (1 data words, 1 pointers)."""


def _write_webhook_pull_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_u32(0, v["batchSize"])
    s.set_u32(1, v["visibilityTimeoutMs"])


def _read_webhook_pull_request(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "batchSize": s.get_u32(0),
        "visibilityTimeoutMs": s.get_u32(1),
    }


_webhook_pull_request_codec = _Codec(1, 1, _write_webhook_pull_request, _read_webhook_pull_request)
"""Wire codec for ``WebhookPullRequest`` (1 data words, 1 pointers)."""


def _write_webhook_header(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_text(1, v["value"])


def _read_webhook_header(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "value": s.get_text(1),
    }


_webhook_header_codec = _Codec(0, 2, _write_webhook_header, _read_webhook_header)
"""Wire codec for ``WebhookHeader`` (0 data words, 2 pointers)."""


def _write_webhook_delivery(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["leaseId"])
    s.set_u64(0, v["receivedAtUnixMs"])
    s.set_u32(2, v["attempt"])
    items = s.init_struct_list(1, len(v["headers"]), 0, 2)
    for item, elem in zip(items, v["headers"], strict=True):
        _webhook_header_codec.write(item, elem, caps)
    s.set_data(2, v["body"])


def _read_webhook_delivery(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "leaseId": s.get_text(0),
        "receivedAtUnixMs": s.get_u64(0),
        "attempt": s.get_u32(2),
        "headers": [_webhook_header_codec.read(item, caps) for item in s.get_struct_list(1, 0, 2)],
        "body": s.get_data(2),
    }


_webhook_delivery_codec = _Codec(2, 3, _write_webhook_delivery, _read_webhook_delivery)
"""Wire codec for ``WebhookDelivery`` (2 data words, 3 pointers)."""


def _write_webhook_pull_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["deliveries"]), 2, 3)
    for item, elem in zip(items, v["deliveries"], strict=True):
        _webhook_delivery_codec.write(item, elem, caps)
    s.set_bool(0, v["missed"])


def _read_webhook_pull_page(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "deliveries": [_webhook_delivery_codec.read(item, caps) for item in s.get_struct_list(0, 2, 3)],
        "missed": s.get_bool(0),
    }


_webhook_pull_page_codec = _Codec(1, 1, _write_webhook_pull_page, _read_webhook_pull_page)
"""Wire codec for ``WebhookPullPage`` (1 data words, 1 pointers)."""


def _write_webhook_pull_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _webhook_pull_page_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown WebhookPullReply union member: {kind}")


def _read_webhook_pull_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _webhook_pull_page_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown WebhookPullReply union member: {disc}")


_webhook_pull_reply_codec = _Codec(1, 1, _write_webhook_pull_reply, _read_webhook_pull_reply)
"""Wire codec for ``WebhookPullReply`` (1 data words, 1 pointers)."""


def _write_ingress_health(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["serving"])
    if v.get("detail") is not None:
        s.set_text(0, v["detail"])


def _read_ingress_health(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "serving": s.get_bool(0),
    }
    detail = s.get_text(0)
    if not (detail == ""):
        out["detail"] = detail
    return out


_ingress_health_codec = _Codec(1, 1, _write_ingress_health, _read_ingress_health)
"""Wire codec for ``IngressHealth`` (1 data words, 1 pointers)."""


def _write_ingress_health_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _ingress_health_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown IngressHealthReply union member: {kind}")


def _read_ingress_health_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _ingress_health_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown IngressHealthReply union member: {disc}")


_ingress_health_reply_codec = _Codec(1, 1, _write_ingress_health_reply, _read_ingress_health_reply)
"""Wire codec for ``IngressHealthReply`` (1 data words, 1 pointers)."""


def _write_webhook_ack_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_text_list(1, v["acks"])
    s.set_text_list(2, v["retries"])


def _read_webhook_ack_request(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "acks": s.get_text_list(1),
        "retries": s.get_text_list(2),
    }


_webhook_ack_request_codec = _Codec(0, 3, _write_webhook_ack_request, _read_webhook_ack_request)
"""Wire codec for ``WebhookAckRequest`` (0 data words, 3 pointers)."""


def _write_webhook_delivered(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_u32(0, v["waiting"])


def _read_webhook_delivered(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "waiting": s.get_u32(0),
    }


_webhook_delivered_codec = _Codec(1, 1, _write_webhook_delivered, _read_webhook_delivered)
"""Wire codec for ``WebhookDelivered`` (1 data words, 1 pointers)."""


def _write_webhook_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_u64(0, v["receivedAtUnixMs"])
    s.set_u64(1, v["deadlineUnixMs"])
    items = s.init_struct_list(1, len(v["headers"]), 0, 2)
    for item, elem in zip(items, v["headers"], strict=True):
        _webhook_header_codec.write(item, elem, caps)
    s.set_data(2, v["body"])


def _read_webhook_request(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "receivedAtUnixMs": s.get_u64(0),
        "deadlineUnixMs": s.get_u64(1),
        "headers": [_webhook_header_codec.read(item, caps) for item in s.get_struct_list(1, 0, 2)],
        "body": s.get_data(2),
    }


_webhook_request_codec = _Codec(2, 3, _write_webhook_request, _read_webhook_request)
"""Wire codec for ``WebhookRequest`` (2 data words, 3 pointers)."""


def _write_webhook_response(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, v["status"])
    if v.get("contentType") is not None:
        s.set_text(0, v["contentType"])
    s.set_data(1, v["body"])


def _read_webhook_response(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "status": s.get_u16(0),
        "body": s.get_data(1),
    }
    content_type = s.get_text(0)
    if not (content_type == ""):
        out["contentType"] = content_type
    return out


_webhook_response_codec = _Codec(1, 2, _write_webhook_response, _read_webhook_response)
"""Wire codec for ``WebhookResponse`` (1 data words, 2 pointers)."""


def _write_webhook_respond_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _webhook_response_codec.write(s.init_struct(0, 1, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown WebhookRespondReply union member: {kind}")


def _read_webhook_respond_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _webhook_response_codec.read(s.get_struct(0, 1, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown WebhookRespondReply union member: {disc}")


_webhook_respond_reply_codec = _Codec(1, 1, _write_webhook_respond_reply, _read_webhook_respond_reply)
"""Wire codec for ``WebhookRespondReply`` (1 data words, 1 pointers)."""


def _write_provision_grant(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.PROVISION_GRANT_KINDS, v["kind"], "ProvisionGrantKind"))
    if v.get("token") is not None:
        s.set_text(0, v["token"])
    if v.get("expiresAtUnixMs") is not None:
        s.set_u64(1, v["expiresAtUnixMs"])


def _read_provision_grant(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "kind": _from_ord(A.PROVISION_GRANT_KINDS, s.get_u16(0), "ProvisionGrantKind"),
    }
    token = s.get_text(0)
    if not (token == ""):
        out["token"] = token
    expires_at_unix_ms = s.get_u64(1)
    if not (expires_at_unix_ms == 0):
        out["expiresAtUnixMs"] = expires_at_unix_ms
    return out


_provision_grant_codec = _Codec(2, 1, _write_provision_grant, _read_provision_grant)
"""Wire codec for ``ProvisionGrant`` (2 data words, 1 pointers)."""


def _write_provision_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("grant") is not None:
        _provision_grant_codec.write(s.init_struct(0, 2, 1), v["grant"], caps)
    s.set_text(1, v["inputsJson"])


def _read_provision_request(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "grant": _provision_grant_codec.read(s.get_struct(0, 2, 1), caps),
        "inputsJson": s.get_text(1),
    }


_provision_request_codec = _Codec(0, 2, _write_provision_request, _read_provision_request)
"""Wire codec for ``ProvisionRequest`` (0 data words, 2 pointers)."""


def _write_provisioned_secret(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_text(1, v["value"])


def _read_provisioned_secret(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "value": s.get_text(1),
    }


_provisioned_secret_codec = _Codec(0, 2, _write_provisioned_secret, _read_provisioned_secret)
"""Wire codec for ``ProvisionedSecret`` (0 data words, 2 pointers)."""


def _write_provisioned(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["settingsJson"])
    items = s.init_struct_list(1, len(v["secrets"]), 0, 2)
    for item, elem in zip(items, v["secrets"], strict=True):
        _provisioned_secret_codec.write(item, elem, caps)
    s.set_text_list(2, v["summary"])


def _read_provisioned(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "settingsJson": s.get_text(0),
        "secrets": [_provisioned_secret_codec.read(item, caps) for item in s.get_struct_list(1, 0, 2)],
        "summary": s.get_text_list(2),
    }


_provisioned_codec = _Codec(0, 3, _write_provisioned, _read_provisioned)
"""Wire codec for ``Provisioned`` (0 data words, 3 pointers)."""


def _write_provision_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _provisioned_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ProvisionReply union member: {kind}")


def _read_provision_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _provisioned_codec.read(s.get_struct(0, 0, 3), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ProvisionReply union member: {disc}")


_provision_reply_codec = _Codec(1, 1, _write_provision_reply, _read_provision_reply)
"""Wire codec for ``ProvisionReply`` (1 data words, 1 pointers)."""


def _write_refresh_credentials_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["accountId"])
    s.set_data(1, v["credentials"])
    if v.get("sourceConfig") is not None:
        _extensible_config_codec.write(s.init_struct(2, 1, 2), v["sourceConfig"], caps)
    s.set_u64(0, v["refreshWithinMs"])


def _read_refresh_credentials_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "accountId": s.get_text(0),
        "credentials": s.get_data(1),
        "sourceConfig": _extensible_config_codec.read(s.get_struct(2, 1, 2), caps),
        "refreshWithinMs": s.get_u64(0),
    }


_refresh_credentials_params_codec = _Codec(1, 3, _write_refresh_credentials_params, _read_refresh_credentials_params)
"""Wire codec for ``RefreshCredentialsParams`` (1 data words, 3 pointers)."""


def _write_refresh_credentials_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("refreshedCredentials") is not None:
        s.set_data(0, v["refreshedCredentials"])
    if v.get("validUntilUnixMs") is not None:
        s.set_u64(0, v["validUntilUnixMs"])


def _read_refresh_credentials_result(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    refreshed_credentials = s.get_data(0)
    if not (len(refreshed_credentials) == 0):
        out["refreshedCredentials"] = refreshed_credentials
    valid_until_unix_ms = s.get_u64(0)
    if not (valid_until_unix_ms == 0):
        out["validUntilUnixMs"] = valid_until_unix_ms
    return out


_refresh_credentials_result_codec = _Codec(1, 1, _write_refresh_credentials_result, _read_refresh_credentials_result)
"""Wire codec for ``RefreshCredentialsResult`` (1 data words, 1 pointers)."""


def _write_refresh_credentials_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _refresh_credentials_result_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown RefreshCredentialsReply union member: {kind}")


def _read_refresh_credentials_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _refresh_credentials_result_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown RefreshCredentialsReply union member: {disc}")


_refresh_credentials_reply_codec = _Codec(1, 1, _write_refresh_credentials_reply, _read_refresh_credentials_reply)
"""Wire codec for ``RefreshCredentialsReply`` (1 data words, 1 pointers)."""


def _write_deprovision_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("grant") is not None:
        _provision_grant_codec.write(s.init_struct(0, 2, 1), v["grant"], caps)


def _read_deprovision_request(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "grant": _provision_grant_codec.read(s.get_struct(0, 2, 1), caps),
    }


_deprovision_request_codec = _Codec(0, 1, _write_deprovision_request, _read_deprovision_request)
"""Wire codec for ``DeprovisionRequest`` (0 data words, 1 pointers)."""


def _write_event_poll_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["ackFollows"])


def _read_event_poll_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "ackFollows": s.get_bool(0),
    }


_event_poll_params_codec = _Codec(1, 0, _write_event_poll_params, _read_event_poll_params)
"""Wire codec for ``EventPollParams`` (1 data words, 0 pointers)."""


def _write_event_ack_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["externalUserIds"])


def _read_event_ack_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "externalUserIds": s.get_text_list(0),
    }


_event_ack_params_codec = _Codec(0, 1, _write_event_ack_params, _read_event_ack_params)
"""Wire codec for ``EventAckParams`` (0 data words, 1 pointers)."""


def _write_listening_sessions_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["cursor"])


def _read_listening_sessions_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "cursor": s.get_text(0),
    }


_listening_sessions_params_codec = _Codec(0, 1, _write_listening_sessions_params, _read_listening_sessions_params)
"""Wire codec for ``ListeningSessionsParams`` (0 data words, 1 pointers)."""


def _write_listening_session(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["sessionId"])
    s.set_text(1, v["externalUserId"])
    if v.get("asin") is not None:
        s.set_text(2, v["asin"])
    if v.get("isbn") is not None:
        s.set_text(3, v["isbn"])
    s.set_u64(0, v["startedAtUnixMs"])
    s.set_u64(1, v["endedAtUnixMs"])
    s.set_f64(2, v["listenedSeconds"])


def _read_listening_session(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "sessionId": s.get_text(0),
        "externalUserId": s.get_text(1),
        "startedAtUnixMs": s.get_u64(0),
        "endedAtUnixMs": s.get_u64(1),
        "listenedSeconds": s.get_f64(2),
    }
    asin = s.get_text(2)
    if not (asin == ""):
        out["asin"] = asin
    isbn = s.get_text(3)
    if not (isbn == ""):
        out["isbn"] = isbn
    return out


_listening_session_codec = _Codec(3, 4, _write_listening_session, _read_listening_session)
"""Wire codec for ``ListeningSession`` (3 data words, 4 pointers)."""


def _write_listening_sessions_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["items"]), 3, 4)
    for item, elem in zip(items, v["items"], strict=True):
        _listening_session_codec.write(item, elem, caps)
    s.set_text(1, v["cursor"])
    s.set_bool(0, v["more"])


def _read_listening_sessions_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "items": [_listening_session_codec.read(item, caps) for item in s.get_struct_list(0, 3, 4)],
        "cursor": s.get_text(1),
        "more": s.get_bool(0),
    }


_listening_sessions_result_codec = _Codec(1, 2, _write_listening_sessions_result, _read_listening_sessions_result)
"""Wire codec for ``ListeningSessionsResult`` (1 data words, 2 pointers)."""


def _write_listening_sessions_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _listening_sessions_result_codec.write(s.init_struct(0, 1, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ListeningSessionsReply union member: {kind}")


def _read_listening_sessions_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _listening_sessions_result_codec.read(s.get_struct(0, 1, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ListeningSessionsReply union member: {disc}")


_listening_sessions_reply_codec = _Codec(1, 1, _write_listening_sessions_reply, _read_listening_sessions_reply)
"""Wire codec for ``ListeningSessionsReply`` (1 data words, 1 pointers)."""


def _write_observability_batch(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.OBSERVABILITY_SIGNALS, v["signal"], "ObservabilitySignal"))
    s.set_u16(1, _ord(A.OBSERVABILITY_ENCODINGS, v["encoding"], "ObservabilityEncoding"))
    s.set_data(0, v["body"])
    s.set_u32(1, v["recordCount"])
    s.set_u32(2, v["attempt"])
    if v.get("droppedRecords") is not None:
        s.set_u64(2, v["droppedRecords"])
    s.set_u16(6, _ord(A.METRICS_TEMPORALITYS, v["temporality"], "MetricsTemporality"))
    s.set_u64(3, v["firstTimeUnixNano"])
    s.set_u64(4, v["lastTimeUnixNano"])


def _read_observability_batch(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "signal": _from_ord(A.OBSERVABILITY_SIGNALS, s.get_u16(0), "ObservabilitySignal"),
        "encoding": _from_ord(A.OBSERVABILITY_ENCODINGS, s.get_u16(1), "ObservabilityEncoding"),
        "body": s.get_data(0),
        "recordCount": s.get_u32(1),
        "attempt": s.get_u32(2),
        "temporality": _from_ord(A.METRICS_TEMPORALITYS, s.get_u16(6), "MetricsTemporality"),
        "firstTimeUnixNano": s.get_u64(3),
        "lastTimeUnixNano": s.get_u64(4),
    }
    dropped_records = s.get_u64(2)
    if not (dropped_records == 0):
        out["droppedRecords"] = dropped_records
    return out


_observability_batch_codec = _Codec(5, 1, _write_observability_batch, _read_observability_batch)
"""Wire codec for ``ObservabilityBatch`` (5 data words, 1 pointers)."""


def _write_observability_partial(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u64(0, v["rejectedRecords"])
    if v.get("message") is not None:
        s.set_text(0, v["message"])


def _read_observability_partial(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "rejectedRecords": s.get_u64(0),
    }
    message = s.get_text(0)
    if not (message == ""):
        out["message"] = message
    return out


_observability_partial_codec = _Codec(1, 1, _write_observability_partial, _read_observability_partial)
"""Wire codec for ``ObservabilityPartial`` (1 data words, 1 pointers)."""


def _write_observability_retry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("retryAfterMs") is not None:
        s.set_u32(0, v["retryAfterMs"])
    if v.get("message") is not None:
        s.set_text(0, v["message"])


def _read_observability_retry(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    retry_after_ms = s.get_u32(0)
    if not (retry_after_ms == 0):
        out["retryAfterMs"] = retry_after_ms
    message = s.get_text(0)
    if not (message == ""):
        out["message"] = message
    return out


_observability_retry_codec = _Codec(1, 1, _write_observability_retry, _read_observability_retry)
"""Wire codec for ``ObservabilityRetry`` (1 data words, 1 pointers)."""


def _write_observability_outcome(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
    elif kind == "partial":
        s.set_u16(0, 1)
        _observability_partial_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "retry":
        s.set_u16(0, 2)
        _observability_retry_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "failed":
        s.set_u16(0, 3)
        s.set_text(0, v["value"])
    else:
        raise ValueError(f"unknown ObservabilityOutcome union member: {kind}")


def _read_observability_outcome(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok"}
    elif disc == 1:
        return {"kind": "partial", "value": _observability_partial_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 2:
        return {"kind": "retry", "value": _observability_retry_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 3:
        return {"kind": "failed", "value": s.get_text(0)}
    raise ValueError(f"unknown ObservabilityOutcome union member: {disc}")


_observability_outcome_codec = _Codec(1, 1, _write_observability_outcome, _read_observability_outcome)
"""Wire codec for ``ObservabilityOutcome`` (1 data words, 1 pointers)."""


def _write_observability_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _observability_outcome_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ObservabilityReply union member: {kind}")


def _read_observability_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _observability_outcome_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ObservabilityReply union member: {disc}")


_observability_reply_codec = _Codec(1, 1, _write_observability_reply, _read_observability_reply)
"""Wire codec for ``ObservabilityReply`` (1 data words, 1 pointers)."""


def _write_observability_query(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["sql"])
    s.set_u64(0, v["startTimeUnixNano"])
    s.set_u64(1, v["endTimeUnixNano"])
    s.set_u32(4, v["maxRows"])
    items = s.init_struct_list(1, len(v["extraRows"]), 0, 2)
    for item, elem in zip(items, v["extraRows"], strict=True):
        _observability_hot_table_codec.write(item, elem, caps)
    s.set_text_list(2, v["skipKeys"])
    s.set_text_list(3, v["pagedOutKeys"])


def _read_observability_query(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "sql": s.get_text(0),
        "startTimeUnixNano": s.get_u64(0),
        "endTimeUnixNano": s.get_u64(1),
        "maxRows": s.get_u32(4),
        "extraRows": [_observability_hot_table_codec.read(item, caps) for item in s.get_struct_list(1, 0, 2)],
        "skipKeys": s.get_text_list(2),
        "pagedOutKeys": s.get_text_list(3),
    }


_observability_query_codec = _Codec(3, 4, _write_observability_query, _read_observability_query)
"""Wire codec for ``ObservabilityQuery`` (3 data words, 4 pointers)."""


def _write_observability_hot_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["tables"])
    s.set_u64(0, v["startTimeUnixNano"])
    s.set_u64(1, v["endTimeUnixNano"])
    s.set_u32(4, v["maxBytes"])


def _read_observability_hot_request(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "tables": s.get_text_list(0),
        "startTimeUnixNano": s.get_u64(0),
        "endTimeUnixNano": s.get_u64(1),
        "maxBytes": s.get_u32(4),
    }


_observability_hot_request_codec = _Codec(3, 1, _write_observability_hot_request, _read_observability_hot_request)
"""Wire codec for ``ObservabilityHotRequest`` (3 data words, 1 pointers)."""


def _write_observability_hot_table(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["table"])
    s.set_data(1, v["parquet"])


def _read_observability_hot_table(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "table": s.get_text(0),
        "parquet": s.get_data(1),
    }


_observability_hot_table_codec = _Codec(0, 2, _write_observability_hot_table, _read_observability_hot_table)
"""Wire codec for ``ObservabilityHotTable`` (0 data words, 2 pointers)."""


def _write_observability_hot_rows(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["tables"]), 0, 2)
    for item, elem in zip(items, v["tables"], strict=True):
        _observability_hot_table_codec.write(item, elem, caps)
    s.set_text_list(1, v["skipKeys"])


def _read_observability_hot_rows(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "tables": [_observability_hot_table_codec.read(item, caps) for item in s.get_struct_list(0, 0, 2)],
        "skipKeys": s.get_text_list(1),
    }


_observability_hot_rows_codec = _Codec(0, 2, _write_observability_hot_rows, _read_observability_hot_rows)
"""Wire codec for ``ObservabilityHotRows`` (0 data words, 2 pointers)."""


def _write_observability_hot_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "rows":
        s.set_u16(0, 0)
        _observability_hot_rows_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "pagedOut":
        s.set_u16(0, 1)
    elif kind == "err":
        s.set_u16(0, 2)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    elif kind == "pagedOutFiles":
        s.set_u16(0, 3)
        _observability_paged_out_files_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    else:
        raise ValueError(f"unknown ObservabilityHotReply union member: {kind}")


def _read_observability_hot_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "rows", "value": _observability_hot_rows_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "pagedOut"}
    elif disc == 2:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    elif disc == 3:
        return {"kind": "pagedOutFiles", "value": _observability_paged_out_files_codec.read(s.get_struct(0, 0, 1), caps)}
    raise ValueError(f"unknown ObservabilityHotReply union member: {disc}")


_observability_hot_reply_codec = _Codec(1, 1, _write_observability_hot_reply, _read_observability_hot_reply)
"""Wire codec for ``ObservabilityHotReply`` (1 data words, 1 pointers)."""


def _write_observability_paged_out_files(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["keys"])


def _read_observability_paged_out_files(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "keys": s.get_text_list(0),
    }


_observability_paged_out_files_codec = _Codec(0, 1, _write_observability_paged_out_files, _read_observability_paged_out_files)
"""Wire codec for ``ObservabilityPagedOutFiles`` (0 data words, 1 pointers)."""


def _write_observability_rows(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["columns"])
    s.set_data(1, v["rows"])
    s.set_bool(0, v["truncated"])
    s.set_text_list(2, v["omittedKeys"])


def _read_observability_rows(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "columns": s.get_text_list(0),
        "rows": s.get_data(1),
        "truncated": s.get_bool(0),
        "omittedKeys": s.get_text_list(2),
    }


_observability_rows_codec = _Codec(1, 3, _write_observability_rows, _read_observability_rows)
"""Wire codec for ``ObservabilityRows`` (1 data words, 3 pointers)."""


def _write_observability_query_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _observability_rows_codec.write(s.init_struct(0, 1, 3), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ObservabilityQueryReply union member: {kind}")


def _read_observability_query_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _observability_rows_codec.read(s.get_struct(0, 1, 3), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ObservabilityQueryReply union member: {disc}")


_observability_query_reply_codec = _Codec(1, 1, _write_observability_query_reply, _read_observability_query_reply)
"""Wire codec for ``ObservabilityQueryReply`` (1 data words, 1 pointers)."""


def _write_personal_fields(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["position"])
    s.set_bool(1, v["finished"])
    s.set_bool(2, v["ratings"])
    s.set_bool(3, v["review"])
    s.set_bool(4, v["readingStatus"])
    s.set_bool(5, v["readingDates"])


def _read_personal_fields(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "position": s.get_bool(0),
        "finished": s.get_bool(1),
        "ratings": s.get_bool(2),
        "review": s.get_bool(3),
        "readingStatus": s.get_bool(4),
        "readingDates": s.get_bool(5),
    }


_personal_fields_codec = _Codec(1, 0, _write_personal_fields, _read_personal_fields)
"""Wire codec for ``PersonalFields`` (1 data words, 0 pointers)."""


def _write_read_personal_state_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["accountId"])
    if v.get("credential") is not None:
        _account_credential_codec.write(s.init_struct(1, 1, 2), v["credential"], caps)
    s.set_text_list(2, v["productIds"])
    s.set_text(3, v["syncToken"])
    s.set_text(4, v["cursor"])
    if v.get("fields") is not None:
        _personal_fields_codec.write(s.init_struct(5, 1, 0), v["fields"], caps)
    items = s.init_struct_list(6, len(v["titles"]), 0, 3)
    for item, elem in zip(items, v["titles"], strict=True):
        _personal_title_ref_codec.write(item, elem, caps)


def _read_read_personal_state_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "accountId": s.get_text(0),
        "credential": _account_credential_codec.read(s.get_struct(1, 1, 2), caps),
        "productIds": s.get_text_list(2),
        "syncToken": s.get_text(3),
        "cursor": s.get_text(4),
        "fields": _personal_fields_codec.read(s.get_struct(5, 1, 0), caps),
        "titles": [_personal_title_ref_codec.read(item, caps) for item in s.get_struct_list(6, 0, 3)],
    }


_read_personal_state_params_codec = _Codec(0, 7, _write_read_personal_state_params, _read_read_personal_state_params)
"""Wire codec for ``ReadPersonalStateParams`` (0 data words, 7 pointers)."""


def _write_personal_state_entry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["productId"])
    if v.get("positionMs") is not None:
        s.set_u64(0, v["positionMs"])
    if v.get("positionChangedAtUnixMs") is not None:
        s.set_u64(1, v["positionChangedAtUnixMs"])
    if v.get("runtimeMs") is not None:
        s.set_u64(2, v["runtimeMs"])
    s.set_u16(12, _ord(A.FINISHED_STATES, v["finished"], "FinishedState"))
    if v.get("finishedChangedAtUnixMs") is not None:
        s.set_u64(4, v["finishedChangedAtUnixMs"])
    if v.get("ratingOverall") is not None:
        s.set_u32(7, v["ratingOverall"])
    if v.get("ratingPerformance") is not None:
        s.set_u32(10, v["ratingPerformance"])
    if v.get("ratingStory") is not None:
        s.set_u32(11, v["ratingStory"])
    if v.get("ratingsChangedAtUnixMs") is not None:
        s.set_u64(6, v["ratingsChangedAtUnixMs"])
    if v.get("reviewTitle") is not None:
        s.set_text(1, v["reviewTitle"])
    if v.get("reviewText") is not None:
        s.set_text(2, v["reviewText"])
    if v.get("reviewChangedAtUnixMs") is not None:
        s.set_u64(7, v["reviewChangedAtUnixMs"])
    if v.get("ratingSteps") is not None:
        s.set_u32(16, v["ratingSteps"])
    s.set_u16(13, _ord(A.READING_STATUSS, v["readingStatus"], "ReadingStatus"))
    if v.get("readingStatusChangedAtUnixMs") is not None:
        s.set_u64(9, v["readingStatusChangedAtUnixMs"])
    if v.get("startedOn") is not None:
        s.set_text(3, v["startedOn"])
    if v.get("finishedOn") is not None:
        s.set_text(4, v["finishedOn"])
    if v.get("readingDatesChangedAtUnixMs") is not None:
        s.set_u64(10, v["readingDatesChangedAtUnixMs"])
    if v.get("storeRef") is not None:
        s.set_text(5, v["storeRef"])


def _read_personal_state_entry(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "productId": s.get_text(0),
        "finished": _from_ord(A.FINISHED_STATES, s.get_u16(12), "FinishedState"),
        "readingStatus": _from_ord(A.READING_STATUSS, s.get_u16(13), "ReadingStatus"),
    }
    position_ms = s.get_u64(0)
    if not (position_ms == 0):
        out["positionMs"] = position_ms
    position_changed_at_unix_ms = s.get_u64(1)
    if not (position_changed_at_unix_ms == 0):
        out["positionChangedAtUnixMs"] = position_changed_at_unix_ms
    runtime_ms = s.get_u64(2)
    if not (runtime_ms == 0):
        out["runtimeMs"] = runtime_ms
    finished_changed_at_unix_ms = s.get_u64(4)
    if not (finished_changed_at_unix_ms == 0):
        out["finishedChangedAtUnixMs"] = finished_changed_at_unix_ms
    rating_overall = s.get_u32(7)
    if not (rating_overall == 0):
        out["ratingOverall"] = rating_overall
    rating_performance = s.get_u32(10)
    if not (rating_performance == 0):
        out["ratingPerformance"] = rating_performance
    rating_story = s.get_u32(11)
    if not (rating_story == 0):
        out["ratingStory"] = rating_story
    ratings_changed_at_unix_ms = s.get_u64(6)
    if not (ratings_changed_at_unix_ms == 0):
        out["ratingsChangedAtUnixMs"] = ratings_changed_at_unix_ms
    review_title = s.get_text(1)
    if not (review_title == ""):
        out["reviewTitle"] = review_title
    review_text = s.get_text(2)
    if not (review_text == ""):
        out["reviewText"] = review_text
    review_changed_at_unix_ms = s.get_u64(7)
    if not (review_changed_at_unix_ms == 0):
        out["reviewChangedAtUnixMs"] = review_changed_at_unix_ms
    rating_steps = s.get_u32(16)
    if not (rating_steps == 0):
        out["ratingSteps"] = rating_steps
    reading_status_changed_at_unix_ms = s.get_u64(9)
    if not (reading_status_changed_at_unix_ms == 0):
        out["readingStatusChangedAtUnixMs"] = reading_status_changed_at_unix_ms
    started_on = s.get_text(3)
    if not (started_on == ""):
        out["startedOn"] = started_on
    finished_on = s.get_text(4)
    if not (finished_on == ""):
        out["finishedOn"] = finished_on
    reading_dates_changed_at_unix_ms = s.get_u64(10)
    if not (reading_dates_changed_at_unix_ms == 0):
        out["readingDatesChangedAtUnixMs"] = reading_dates_changed_at_unix_ms
    store_ref = s.get_text(5)
    if not (store_ref == ""):
        out["storeRef"] = store_ref
    return out


_personal_state_entry_codec = _Codec(11, 6, _write_personal_state_entry, _read_personal_state_entry)
"""Wire codec for ``PersonalStateEntry`` (11 data words, 6 pointers)."""


def _write_read_personal_state_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["entries"]), 11, 6)
    for item, elem in zip(items, v["entries"], strict=True):
        _personal_state_entry_codec.write(item, elem, caps)
    s.set_text(1, v["nextCursor"])
    s.set_text(2, v["syncToken"])
    if v.get("refreshedCredentials") is not None:
        s.set_data(3, v["refreshedCredentials"])


def _read_read_personal_state_result(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "entries": [_personal_state_entry_codec.read(item, caps) for item in s.get_struct_list(0, 11, 6)],
        "nextCursor": s.get_text(1),
        "syncToken": s.get_text(2),
    }
    refreshed_credentials = s.get_data(3)
    if not (len(refreshed_credentials) == 0):
        out["refreshedCredentials"] = refreshed_credentials
    return out


_read_personal_state_result_codec = _Codec(0, 4, _write_read_personal_state_result, _read_read_personal_state_result)
"""Wire codec for ``ReadPersonalStateResult`` (0 data words, 4 pointers)."""


def _write_read_personal_state_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _read_personal_state_result_codec.write(s.init_struct(0, 0, 4), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ReadPersonalStateReply union member: {kind}")


def _read_read_personal_state_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _read_personal_state_result_codec.read(s.get_struct(0, 0, 4), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ReadPersonalStateReply union member: {disc}")


_read_personal_state_reply_codec = _Codec(1, 1, _write_read_personal_state_reply, _read_read_personal_state_reply)
"""Wire codec for ``ReadPersonalStateReply`` (1 data words, 1 pointers)."""


def _write_list_wanted_titles_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["accountId"])
    if v.get("credential") is not None:
        _account_credential_codec.write(s.init_struct(1, 1, 2), v["credential"], caps)
    s.set_text(2, v["cursor"])


def _read_list_wanted_titles_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "accountId": s.get_text(0),
        "credential": _account_credential_codec.read(s.get_struct(1, 1, 2), caps),
        "cursor": s.get_text(2),
    }


_list_wanted_titles_params_codec = _Codec(0, 3, _write_list_wanted_titles_params, _read_list_wanted_titles_params)
"""Wire codec for ``ListWantedTitlesParams`` (0 data words, 3 pointers)."""


def _write_wanted_title(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["storeRef"])
    s.set_text(1, v["title"])
    s.set_text_list(2, v["authors"])
    items = s.init_struct_list(3, len(v["identifiers"]), 1, 2)
    for item, elem in zip(items, v["identifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    items = s.init_struct_list(4, len(v["otherIdentifiers"]), 1, 2)
    for item, elem in zip(items, v["otherIdentifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    if v.get("coverUrl") is not None:
        s.set_text(5, v["coverUrl"])


def _read_wanted_title(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "storeRef": s.get_text(0),
        "title": s.get_text(1),
        "authors": s.get_text_list(2),
        "identifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(3, 1, 2)],
        "otherIdentifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(4, 1, 2)],
    }
    cover_url = s.get_text(5)
    if not (cover_url == ""):
        out["coverUrl"] = cover_url
    return out


_wanted_title_codec = _Codec(0, 6, _write_wanted_title, _read_wanted_title)
"""Wire codec for ``WantedTitle`` (0 data words, 6 pointers)."""


def _write_wanted_titles(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["titles"]), 0, 6)
    for item, elem in zip(items, v["titles"], strict=True):
        _wanted_title_codec.write(item, elem, caps)
    s.set_text(1, v["nextCursor"])
    if v.get("refreshedCredentials") is not None:
        s.set_data(2, v["refreshedCredentials"])


def _read_wanted_titles(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "titles": [_wanted_title_codec.read(item, caps) for item in s.get_struct_list(0, 0, 6)],
        "nextCursor": s.get_text(1),
    }
    refreshed_credentials = s.get_data(2)
    if not (len(refreshed_credentials) == 0):
        out["refreshedCredentials"] = refreshed_credentials
    return out


_wanted_titles_codec = _Codec(0, 3, _write_wanted_titles, _read_wanted_titles)
"""Wire codec for ``WantedTitles`` (0 data words, 3 pointers)."""


def _write_wanted_titles_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _wanted_titles_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown WantedTitlesReply union member: {kind}")


def _read_wanted_titles_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _wanted_titles_codec.read(s.get_struct(0, 0, 3), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown WantedTitlesReply union member: {disc}")


_wanted_titles_reply_codec = _Codec(1, 1, _write_wanted_titles_reply, _read_wanted_titles_reply)
"""Wire codec for ``WantedTitlesReply`` (1 data words, 1 pointers)."""


def _write_personal_state_change(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("fields") is not None:
        _personal_fields_codec.write(s.init_struct(0, 1, 0), v["fields"], caps)
    if v.get("entry") is not None:
        _personal_state_entry_codec.write(s.init_struct(1, 11, 6), v["entry"], caps)


def _read_personal_state_change(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "fields": _personal_fields_codec.read(s.get_struct(0, 1, 0), caps),
        "entry": _personal_state_entry_codec.read(s.get_struct(1, 11, 6), caps),
    }


_personal_state_change_codec = _Codec(0, 2, _write_personal_state_change, _read_personal_state_change)
"""Wire codec for ``PersonalStateChange`` (0 data words, 2 pointers)."""


def _write_write_personal_state_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["accountId"])
    if v.get("credential") is not None:
        _account_credential_codec.write(s.init_struct(1, 1, 2), v["credential"], caps)
    items = s.init_struct_list(2, len(v["changes"]), 0, 2)
    for item, elem in zip(items, v["changes"], strict=True):
        _personal_state_change_codec.write(item, elem, caps)


def _read_write_personal_state_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "accountId": s.get_text(0),
        "credential": _account_credential_codec.read(s.get_struct(1, 1, 2), caps),
        "changes": [_personal_state_change_codec.read(item, caps) for item in s.get_struct_list(2, 0, 2)],
    }


_write_personal_state_params_codec = _Codec(0, 3, _write_write_personal_state_params, _read_write_personal_state_params)
"""Wire codec for ``WritePersonalStateParams`` (0 data words, 3 pointers)."""


def _write_personal_write_outcome(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["productId"])
    s.set_u16(0, _ord(A.PERSONAL_WRITE_STATUSS, v["status"], "PersonalWriteStatus"))
    if v.get("code") is not None:
        s.set_text(1, v["code"])
    if v.get("message") is not None:
        s.set_text(2, v["message"])


def _read_personal_write_outcome(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "productId": s.get_text(0),
        "status": _from_ord(A.PERSONAL_WRITE_STATUSS, s.get_u16(0), "PersonalWriteStatus"),
    }
    code = s.get_text(1)
    if not (code == ""):
        out["code"] = code
    message = s.get_text(2)
    if not (message == ""):
        out["message"] = message
    return out


_personal_write_outcome_codec = _Codec(1, 3, _write_personal_write_outcome, _read_personal_write_outcome)
"""Wire codec for ``PersonalWriteOutcome`` (1 data words, 3 pointers)."""


def _write_write_personal_state_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["outcomes"]), 1, 3)
    for item, elem in zip(items, v["outcomes"], strict=True):
        _personal_write_outcome_codec.write(item, elem, caps)
    if v.get("refreshedCredentials") is not None:
        s.set_data(1, v["refreshedCredentials"])
    if v.get("stopCode") is not None:
        s.set_text(2, v["stopCode"])
    if v.get("stopMessage") is not None:
        s.set_text(3, v["stopMessage"])
    if v.get("stopRetryAfterMs") is not None:
        s.set_u64(0, v["stopRetryAfterMs"])


def _read_write_personal_state_result(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "outcomes": [_personal_write_outcome_codec.read(item, caps) for item in s.get_struct_list(0, 1, 3)],
    }
    refreshed_credentials = s.get_data(1)
    if not (len(refreshed_credentials) == 0):
        out["refreshedCredentials"] = refreshed_credentials
    stop_code = s.get_text(2)
    if not (stop_code == ""):
        out["stopCode"] = stop_code
    stop_message = s.get_text(3)
    if not (stop_message == ""):
        out["stopMessage"] = stop_message
    stop_retry_after_ms = s.get_u64(0)
    if not (stop_retry_after_ms == 0):
        out["stopRetryAfterMs"] = stop_retry_after_ms
    return out


_write_personal_state_result_codec = _Codec(1, 4, _write_write_personal_state_result, _read_write_personal_state_result)
"""Wire codec for ``WritePersonalStateResult`` (1 data words, 4 pointers)."""


def _write_write_personal_state_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _write_personal_state_result_codec.write(s.init_struct(0, 1, 4), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown WritePersonalStateReply union member: {kind}")


def _read_write_personal_state_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _write_personal_state_result_codec.read(s.get_struct(0, 1, 4), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown WritePersonalStateReply union member: {disc}")


_write_personal_state_reply_codec = _Codec(1, 1, _write_write_personal_state_reply, _read_write_personal_state_reply)
"""Wire codec for ``WritePersonalStateReply`` (1 data words, 1 pointers)."""


def _write_book_search(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("query") is not None:
        s.set_text(0, v["query"])
    if v.get("forPatron") is not None:
        s.set_text(1, v["forPatron"])
    if v.get("cursor") is not None:
        s.set_text(2, v["cursor"])
    if v.get("limit") is not None:
        s.set_u32(0, v["limit"])


def _read_book_search(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    query = s.get_text(0)
    if not (query == ""):
        out["query"] = query
    for_patron = s.get_text(1)
    if not (for_patron == ""):
        out["forPatron"] = for_patron
    cursor = s.get_text(2)
    if not (cursor == ""):
        out["cursor"] = cursor
    limit = s.get_u32(0)
    if not (limit == 0):
        out["limit"] = limit
    return out


_book_search_codec = _Codec(1, 3, _write_book_search, _read_book_search)
"""Wire codec for ``BookSearch`` (1 data words, 3 pointers)."""


def _write_book_summary(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["workId"])
    s.set_u16(0, _ord(A.WORK_KINDS, v["kind"], "WorkKind"))
    s.set_text(1, v["title"])
    if v.get("authors") is not None:
        s.set_text(2, v["authors"])
    if v.get("series") is not None:
        s.set_text(3, v["series"])
    if v.get("seriesPosition") is not None:
        s.set_text(4, v["seriesPosition"])
    if v.get("lengthMinutes") is not None:
        s.set_u64(1, v["lengthMinutes"])
    s.set_u64(2, v["addedAtUnixMs"])


def _read_book_summary(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "workId": s.get_text(0),
        "kind": _from_ord(A.WORK_KINDS, s.get_u16(0), "WorkKind"),
        "title": s.get_text(1),
        "addedAtUnixMs": s.get_u64(2),
    }
    authors = s.get_text(2)
    if not (authors == ""):
        out["authors"] = authors
    series = s.get_text(3)
    if not (series == ""):
        out["series"] = series
    series_position = s.get_text(4)
    if not (series_position == ""):
        out["seriesPosition"] = series_position
    length_minutes = s.get_u64(1)
    if not (length_minutes == 0):
        out["lengthMinutes"] = length_minutes
    return out


_book_summary_codec = _Codec(3, 5, _write_book_summary, _read_book_summary)
"""Wire codec for ``BookSummary`` (3 data words, 5 pointers)."""


def _write_book_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["books"]), 3, 5)
    for item, elem in zip(items, v["books"], strict=True):
        _book_summary_codec.write(item, elem, caps)
    if v.get("cursor") is not None:
        s.set_text(1, v["cursor"])


def _read_book_page(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "books": [_book_summary_codec.read(item, caps) for item in s.get_struct_list(0, 3, 5)],
    }
    cursor = s.get_text(1)
    if not (cursor == ""):
        out["cursor"] = cursor
    return out


_book_page_codec = _Codec(0, 2, _write_book_page, _read_book_page)
"""Wire codec for ``BookPage`` (0 data words, 2 pointers)."""


def _write_book_page_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _book_page_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown BookPageReply union member: {kind}")


def _read_book_page_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _book_page_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown BookPageReply union member: {disc}")


_book_page_reply_codec = _Codec(1, 1, _write_book_page_reply, _read_book_page_reply)
"""Wire codec for ``BookPageReply`` (1 data words, 1 pointers)."""


def _write_book_lookup(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("book") is not None:
        _book_ref_codec.write(s.init_struct(0, 0, 6), v["book"], caps)
    if v.get("forPatron") is not None:
        s.set_text(1, v["forPatron"])


def _read_book_lookup(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "book": _book_ref_codec.read(s.get_struct(0, 0, 6), caps),
    }
    for_patron = s.get_text(1)
    if not (for_patron == ""):
        out["forPatron"] = for_patron
    return out


_book_lookup_codec = _Codec(0, 2, _write_book_lookup, _read_book_lookup)
"""Wire codec for ``BookLookup`` (0 data words, 2 pointers)."""


def _write_library_edition(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["editionId"])
    s.set_text(1, v["title"])
    s.set_u16(0, _ord(A.MEDIA_KINDS, v["mediaKind"], "MediaKind"))
    if v.get("language") is not None:
        s.set_text(2, v["language"])
    if v.get("durationMinutes") is not None:
        s.set_u64(1, v["durationMinutes"])
    if v.get("publishedAt") is not None:
        s.set_text(3, v["publishedAt"])
    if v.get("asin") is not None:
        s.set_text(4, v["asin"])
    if v.get("isbn") is not None:
        s.set_text(5, v["isbn"])
    if v.get("coverUrl") is not None:
        s.set_text(6, v["coverUrl"])


def _read_library_edition(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "editionId": s.get_text(0),
        "title": s.get_text(1),
        "mediaKind": _from_ord(A.MEDIA_KINDS, s.get_u16(0), "MediaKind"),
    }
    language = s.get_text(2)
    if not (language == ""):
        out["language"] = language
    duration_minutes = s.get_u64(1)
    if not (duration_minutes == 0):
        out["durationMinutes"] = duration_minutes
    published_at = s.get_text(3)
    if not (published_at == ""):
        out["publishedAt"] = published_at
    asin = s.get_text(4)
    if not (asin == ""):
        out["asin"] = asin
    isbn = s.get_text(5)
    if not (isbn == ""):
        out["isbn"] = isbn
    cover_url = s.get_text(6)
    if not (cover_url == ""):
        out["coverUrl"] = cover_url
    return out


_library_edition_codec = _Codec(2, 7, _write_library_edition, _read_library_edition)
"""Wire codec for ``LibraryEdition`` (2 data words, 7 pointers)."""


def _write_library_name(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.LIBRARY_NAME_KINDS, v["kind"], "LibraryNameKind"))
    s.set_text(0, v["id"])
    s.set_text(1, v["name"])


def _read_library_name(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "kind": _from_ord(A.LIBRARY_NAME_KINDS, s.get_u16(0), "LibraryNameKind"),
        "id": s.get_text(0),
        "name": s.get_text(1),
    }


_library_name_codec = _Codec(1, 2, _write_library_name, _read_library_name)
"""Wire codec for ``LibraryName`` (1 data words, 2 pointers)."""


def _write_library_book(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["workId"])
    s.set_u16(0, _ord(A.WORK_KINDS, v["kind"], "WorkKind"))
    s.set_text(1, v["title"])
    if v.get("description") is not None:
        s.set_text(2, v["description"])
    if v.get("seriesPosition") is not None:
        s.set_text(3, v["seriesPosition"])
    s.set_text_list(4, v["genres"])
    items = s.init_struct_list(5, len(v["names"]), 1, 2)
    for item, elem in zip(items, v["names"], strict=True):
        _library_name_codec.write(item, elem, caps)
    items = s.init_struct_list(6, len(v["editions"]), 2, 7)
    for item, elem in zip(items, v["editions"], strict=True):
        _library_edition_codec.write(item, elem, caps)
    s.set_bool(16, v["held"])
    if v.get("libraryUrl") is not None:
        s.set_text(7, v["libraryUrl"])


def _read_library_book(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "workId": s.get_text(0),
        "kind": _from_ord(A.WORK_KINDS, s.get_u16(0), "WorkKind"),
        "title": s.get_text(1),
        "genres": s.get_text_list(4),
        "names": [_library_name_codec.read(item, caps) for item in s.get_struct_list(5, 1, 2)],
        "editions": [_library_edition_codec.read(item, caps) for item in s.get_struct_list(6, 2, 7)],
        "held": s.get_bool(16),
    }
    description = s.get_text(2)
    if not (description == ""):
        out["description"] = description
    series_position = s.get_text(3)
    if not (series_position == ""):
        out["seriesPosition"] = series_position
    library_url = s.get_text(7)
    if not (library_url == ""):
        out["libraryUrl"] = library_url
    return out


_library_book_codec = _Codec(1, 8, _write_library_book, _read_library_book)
"""Wire codec for ``LibraryBook`` (1 data words, 8 pointers)."""


def _write_library_book_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _library_book_codec.write(s.init_struct(0, 1, 8), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown LibraryBookReply union member: {kind}")


def _read_library_book_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _library_book_codec.read(s.get_struct(0, 1, 8), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown LibraryBookReply union member: {disc}")


_library_book_reply_codec = _Codec(1, 1, _write_library_book_reply, _read_library_book_reply)
"""Wire codec for ``LibraryBookReply`` (1 data words, 1 pointers)."""


def _write_name_query(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.LIBRARY_NAME_KINDS, v["kind"], "LibraryNameKind"))
    if v.get("forPatron") is not None:
        s.set_text(0, v["forPatron"])
    if v.get("cursor") is not None:
        s.set_text(1, v["cursor"])
    if v.get("limit") is not None:
        s.set_u32(1, v["limit"])


def _read_name_query(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "kind": _from_ord(A.LIBRARY_NAME_KINDS, s.get_u16(0), "LibraryNameKind"),
    }
    for_patron = s.get_text(0)
    if not (for_patron == ""):
        out["forPatron"] = for_patron
    cursor = s.get_text(1)
    if not (cursor == ""):
        out["cursor"] = cursor
    limit = s.get_u32(1)
    if not (limit == 0):
        out["limit"] = limit
    return out


_name_query_codec = _Codec(1, 2, _write_name_query, _read_name_query)
"""Wire codec for ``NameQuery`` (1 data words, 2 pointers)."""


def _write_name_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["names"]), 1, 2)
    for item, elem in zip(items, v["names"], strict=True):
        _library_name_codec.write(item, elem, caps)
    if v.get("cursor") is not None:
        s.set_text(1, v["cursor"])


def _read_name_page(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "names": [_library_name_codec.read(item, caps) for item in s.get_struct_list(0, 1, 2)],
    }
    cursor = s.get_text(1)
    if not (cursor == ""):
        out["cursor"] = cursor
    return out


_name_page_codec = _Codec(0, 2, _write_name_page, _read_name_page)
"""Wire codec for ``NamePage`` (0 data words, 2 pointers)."""


def _write_name_page_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _name_page_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown NamePageReply union member: {kind}")


def _read_name_page_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _name_page_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown NamePageReply union member: {disc}")


_name_page_reply_codec = _Codec(1, 1, _write_name_page_reply, _read_name_page_reply)
"""Wire codec for ``NamePageReply`` (1 data words, 1 pointers)."""


def _write_download_query(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.DOWNLOAD_FILTERS, v["state"], "DownloadFilter"))
    if v.get("workId") is not None:
        s.set_text(0, v["workId"])
    if v.get("cursor") is not None:
        s.set_text(1, v["cursor"])
    if v.get("limit") is not None:
        s.set_u32(1, v["limit"])


def _read_download_query(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "state": _from_ord(A.DOWNLOAD_FILTERS, s.get_u16(0), "DownloadFilter"),
    }
    work_id = s.get_text(0)
    if not (work_id == ""):
        out["workId"] = work_id
    cursor = s.get_text(1)
    if not (cursor == ""):
        out["cursor"] = cursor
    limit = s.get_u32(1)
    if not (limit == 0):
        out["limit"] = limit
    return out


_download_query_codec = _Codec(1, 2, _write_download_query, _read_download_query)
"""Wire codec for ``DownloadQuery`` (1 data words, 2 pointers)."""


def _write_download_entry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("workId") is not None:
        s.set_text(0, v["workId"])
    s.set_text(1, v["editionId"])
    s.set_text(2, v["title"])
    s.set_u16(0, _ord(A.DOWNLOAD_STATES, v["state"], "DownloadState"))
    s.set_u64(1, v["changedAtUnixMs"])


def _read_download_entry(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "editionId": s.get_text(1),
        "title": s.get_text(2),
        "state": _from_ord(A.DOWNLOAD_STATES, s.get_u16(0), "DownloadState"),
        "changedAtUnixMs": s.get_u64(1),
    }
    work_id = s.get_text(0)
    if not (work_id == ""):
        out["workId"] = work_id
    return out


_download_entry_codec = _Codec(2, 3, _write_download_entry, _read_download_entry)
"""Wire codec for ``DownloadEntry`` (2 data words, 3 pointers)."""


def _write_download_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["downloads"]), 2, 3)
    for item, elem in zip(items, v["downloads"], strict=True):
        _download_entry_codec.write(item, elem, caps)
    if v.get("cursor") is not None:
        s.set_text(1, v["cursor"])


def _read_download_page(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "downloads": [_download_entry_codec.read(item, caps) for item in s.get_struct_list(0, 2, 3)],
    }
    cursor = s.get_text(1)
    if not (cursor == ""):
        out["cursor"] = cursor
    return out


_download_page_codec = _Codec(0, 2, _write_download_page, _read_download_page)
"""Wire codec for ``DownloadPage`` (0 data words, 2 pointers)."""


def _write_download_page_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _download_page_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown DownloadPageReply union member: {kind}")


def _read_download_page_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _download_page_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown DownloadPageReply union member: {disc}")


_download_page_reply_codec = _Codec(1, 1, _write_download_page_reply, _read_download_page_reply)
"""Wire codec for ``DownloadPageReply`` (1 data words, 1 pointers)."""


def _write_download_ask(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("book") is not None:
        _book_ref_codec.write(s.init_struct(0, 0, 6), v["book"], caps)
    if v.get("forPatron") is not None:
        s.set_text(1, v["forPatron"])


def _read_download_ask(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "book": _book_ref_codec.read(s.get_struct(0, 0, 6), caps),
    }
    for_patron = s.get_text(1)
    if not (for_patron == ""):
        out["forPatron"] = for_patron
    return out


_download_ask_codec = _Codec(0, 2, _write_download_ask, _read_download_ask)
"""Wire codec for ``DownloadAsk`` (0 data words, 2 pointers)."""


def _write_download_asked(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.DOWNLOAD_ASK_OUTCOMES, v["outcome"], "DownloadAskOutcome"))


def _read_download_asked(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "outcome": _from_ord(A.DOWNLOAD_ASK_OUTCOMES, s.get_u16(0), "DownloadAskOutcome"),
    }


_download_asked_codec = _Codec(1, 0, _write_download_asked, _read_download_asked)
"""Wire codec for ``DownloadAsked`` (1 data words, 0 pointers)."""


def _write_download_ask_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _download_asked_codec.write(s.init_struct(0, 1, 0), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown DownloadAskReply union member: {kind}")


def _read_download_ask_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _download_asked_codec.read(s.get_struct(0, 1, 0), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown DownloadAskReply union member: {disc}")


_download_ask_reply_codec = _Codec(1, 1, _write_download_ask_reply, _read_download_ask_reply)
"""Wire codec for ``DownloadAskReply`` (1 data words, 1 pointers)."""


def _write_holding_query(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("workId") is not None:
        s.set_text(0, v["workId"])
    if v.get("patronId") is not None:
        s.set_text(1, v["patronId"])
    if v.get("cursor") is not None:
        s.set_text(2, v["cursor"])
    if v.get("limit") is not None:
        s.set_u32(0, v["limit"])


def _read_holding_query(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    work_id = s.get_text(0)
    if not (work_id == ""):
        out["workId"] = work_id
    patron_id = s.get_text(1)
    if not (patron_id == ""):
        out["patronId"] = patron_id
    cursor = s.get_text(2)
    if not (cursor == ""):
        out["cursor"] = cursor
    limit = s.get_u32(0)
    if not (limit == 0):
        out["limit"] = limit
    return out


_holding_query_codec = _Codec(1, 3, _write_holding_query, _read_holding_query)
"""Wire codec for ``HoldingQuery`` (1 data words, 3 pointers)."""


def _write_holding_entry(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("patronId") is not None:
        s.set_text(0, v["patronId"])
    if v.get("workId") is not None:
        s.set_text(1, v["workId"])
    s.set_text(2, v["editionId"])
    s.set_text(3, v["pluginKey"])
    s.set_bool(0, v["downloadable"])
    s.set_u64(1, v["addedAtUnixMs"])


def _read_holding_entry(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "editionId": s.get_text(2),
        "pluginKey": s.get_text(3),
        "downloadable": s.get_bool(0),
        "addedAtUnixMs": s.get_u64(1),
    }
    patron_id = s.get_text(0)
    if not (patron_id == ""):
        out["patronId"] = patron_id
    work_id = s.get_text(1)
    if not (work_id == ""):
        out["workId"] = work_id
    return out


_holding_entry_codec = _Codec(2, 4, _write_holding_entry, _read_holding_entry)
"""Wire codec for ``HoldingEntry`` (2 data words, 4 pointers)."""


def _write_holding_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["holdings"]), 2, 4)
    for item, elem in zip(items, v["holdings"], strict=True):
        _holding_entry_codec.write(item, elem, caps)
    if v.get("cursor") is not None:
        s.set_text(1, v["cursor"])


def _read_holding_page(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "holdings": [_holding_entry_codec.read(item, caps) for item in s.get_struct_list(0, 2, 4)],
    }
    cursor = s.get_text(1)
    if not (cursor == ""):
        out["cursor"] = cursor
    return out


_holding_page_codec = _Codec(0, 2, _write_holding_page, _read_holding_page)
"""Wire codec for ``HoldingPage`` (0 data words, 2 pointers)."""


def _write_holding_page_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _holding_page_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown HoldingPageReply union member: {kind}")


def _read_holding_page_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _holding_page_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown HoldingPageReply union member: {disc}")


_holding_page_reply_codec = _Codec(1, 1, _write_holding_page_reply, _read_holding_page_reply)
"""Wire codec for ``HoldingPageReply`` (1 data words, 1 pointers)."""


def _write_fingerprint_query(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("cursor") is not None:
        s.set_text(0, v["cursor"])
    if v.get("limit") is not None:
        s.set_u32(0, v["limit"])


def _read_fingerprint_query(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    cursor = s.get_text(0)
    if not (cursor == ""):
        out["cursor"] = cursor
    limit = s.get_u32(0)
    if not (limit == 0):
        out["limit"] = limit
    return out


_fingerprint_query_codec = _Codec(1, 1, _write_fingerprint_query, _read_fingerprint_query)
"""Wire codec for ``FingerprintQuery`` (1 data words, 1 pointers)."""


def _write_audio_fingerprint(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["algorithm"])
    s.set_text(1, v["digest"])
    s.set_u32(0, v["hashes"])
    s.set_u64(1, v["durationMs"])


def _read_audio_fingerprint(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "algorithm": s.get_text(0),
        "digest": s.get_text(1),
        "hashes": s.get_u32(0),
        "durationMs": s.get_u64(1),
    }


_audio_fingerprint_codec = _Codec(2, 2, _write_audio_fingerprint, _read_audio_fingerprint)
"""Wire codec for ``AudioFingerprint`` (2 data words, 2 pointers)."""


def _write_fingerprinted_copy(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("workId") is not None:
        s.set_text(0, v["workId"])
    s.set_text(1, v["editionId"])
    items = s.init_struct_list(2, len(v["identifiers"]), 1, 2)
    for item, elem in zip(items, v["identifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    if v.get("store") is not None:
        s.set_text(3, v["store"])
    items = s.init_struct_list(4, len(v["files"]), 2, 2)
    for item, elem in zip(items, v["files"], strict=True):
        _audio_fingerprint_codec.write(item, elem, caps)
    items = s.init_struct_list(5, len(v["storeIdentifiers"]), 1, 2)
    for item, elem in zip(items, v["storeIdentifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)


def _read_fingerprinted_copy(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "editionId": s.get_text(1),
        "identifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(2, 1, 2)],
        "files": [_audio_fingerprint_codec.read(item, caps) for item in s.get_struct_list(4, 2, 2)],
        "storeIdentifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(5, 1, 2)],
    }
    work_id = s.get_text(0)
    if not (work_id == ""):
        out["workId"] = work_id
    store = s.get_text(3)
    if not (store == ""):
        out["store"] = store
    return out


_fingerprinted_copy_codec = _Codec(0, 6, _write_fingerprinted_copy, _read_fingerprinted_copy)
"""Wire codec for ``FingerprintedCopy`` (0 data words, 6 pointers)."""


def _write_fingerprint_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["copies"]), 0, 6)
    for item, elem in zip(items, v["copies"], strict=True):
        _fingerprinted_copy_codec.write(item, elem, caps)
    if v.get("cursor") is not None:
        s.set_text(1, v["cursor"])


def _read_fingerprint_page(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "copies": [_fingerprinted_copy_codec.read(item, caps) for item in s.get_struct_list(0, 0, 6)],
    }
    cursor = s.get_text(1)
    if not (cursor == ""):
        out["cursor"] = cursor
    return out


_fingerprint_page_codec = _Codec(0, 2, _write_fingerprint_page, _read_fingerprint_page)
"""Wire codec for ``FingerprintPage`` (0 data words, 2 pointers)."""


def _write_fingerprint_page_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _fingerprint_page_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown FingerprintPageReply union member: {kind}")


def _read_fingerprint_page_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _fingerprint_page_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown FingerprintPageReply union member: {disc}")


_fingerprint_page_reply_codec = _Codec(1, 1, _write_fingerprint_page_reply, _read_fingerprint_page_reply)
"""Wire codec for ``FingerprintPageReply`` (1 data words, 1 pointers)."""


def _write_fingerprint_read(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["digest"])
    s.set_u32(0, v["offset"])


def _read_fingerprint_read(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "digest": s.get_text(0),
        "offset": s.get_u32(0),
    }


_fingerprint_read_codec = _Codec(1, 1, _write_fingerprint_read, _read_fingerprint_read)
"""Wire codec for ``FingerprintRead`` (1 data words, 1 pointers)."""


def _write_fingerprint_bytes(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_data(0, v["bytes"])
    s.set_u32(0, v["size"])


def _read_fingerprint_bytes(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "bytes": s.get_data(0),
        "size": s.get_u32(0),
    }


_fingerprint_bytes_codec = _Codec(1, 1, _write_fingerprint_bytes, _read_fingerprint_bytes)
"""Wire codec for ``FingerprintBytes`` (1 data words, 1 pointers)."""


def _write_fingerprint_bytes_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _fingerprint_bytes_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown FingerprintBytesReply union member: {kind}")


def _read_fingerprint_bytes_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _fingerprint_bytes_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown FingerprintBytesReply union member: {disc}")


_fingerprint_bytes_reply_codec = _Codec(1, 1, _write_fingerprint_bytes_reply, _read_fingerprint_bytes_reply)
"""Wire codec for ``FingerprintBytesReply`` (1 data words, 1 pointers)."""


def _write_listing_query(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("cursor") is not None:
        s.set_text(0, v["cursor"])
    if v.get("limit") is not None:
        s.set_u32(0, v["limit"])


def _read_listing_query(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
    }
    cursor = s.get_text(0)
    if not (cursor == ""):
        out["cursor"] = cursor
    limit = s.get_u32(0)
    if not (limit == 0):
        out["limit"] = limit
    return out


_listing_query_codec = _Codec(1, 1, _write_listing_query, _read_listing_query)
"""Wire codec for ``ListingQuery`` (1 data words, 1 pointers)."""


def _write_edition_listing(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("workId") is not None:
        s.set_text(0, v["workId"])
    s.set_text(1, v["editionId"])
    items = s.init_struct_list(2, len(v["identifiers"]), 1, 2)
    for item, elem in zip(items, v["identifiers"], strict=True):
        _identifier_codec.write(item, elem, caps)
    if v.get("sourcePackage") is not None:
        s.set_text(3, v["sourcePackage"])
    s.set_u16(0, _ord(A.MEDIA_KINDS, v["mediaKind"], "MediaKind"))
    s.set_text(4, v["title"])
    if v.get("subtitle") is not None:
        s.set_text(5, v["subtitle"])
    s.set_text_list(6, v["authors"])
    s.set_text_list(7, v["narrators"])
    items = s.init_struct_list(8, len(v["series"]), 0, 3)
    for item, elem in zip(items, v["series"], strict=True):
        _series_entry_codec.write(item, elem, caps)
    if v.get("publisher") is not None:
        s.set_text(9, v["publisher"])
    if v.get("publishedAt") is not None:
        s.set_text(10, v["publishedAt"])
    if v.get("lengthMinutes") is not None:
        s.set_u64(1, v["lengthMinutes"])
    if v.get("language") is not None:
        s.set_text(11, v["language"])
    s.set_u16(1, _ord(A.ABRIDGEMENTS, v["abridgement"], "Abridgement"))


def _read_edition_listing(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "editionId": s.get_text(1),
        "identifiers": [_identifier_codec.read(item, caps) for item in s.get_struct_list(2, 1, 2)],
        "mediaKind": _from_ord(A.MEDIA_KINDS, s.get_u16(0), "MediaKind"),
        "title": s.get_text(4),
        "authors": s.get_text_list(6),
        "narrators": s.get_text_list(7),
        "series": [_series_entry_codec.read(item, caps) for item in s.get_struct_list(8, 0, 3)],
        "abridgement": _from_ord(A.ABRIDGEMENTS, s.get_u16(1), "Abridgement"),
    }
    work_id = s.get_text(0)
    if not (work_id == ""):
        out["workId"] = work_id
    source_package = s.get_text(3)
    if not (source_package == ""):
        out["sourcePackage"] = source_package
    subtitle = s.get_text(5)
    if not (subtitle == ""):
        out["subtitle"] = subtitle
    publisher = s.get_text(9)
    if not (publisher == ""):
        out["publisher"] = publisher
    published_at = s.get_text(10)
    if not (published_at == ""):
        out["publishedAt"] = published_at
    length_minutes = s.get_u64(1)
    if not (length_minutes == 0):
        out["lengthMinutes"] = length_minutes
    language = s.get_text(11)
    if not (language == ""):
        out["language"] = language
    return out


_edition_listing_codec = _Codec(2, 12, _write_edition_listing, _read_edition_listing)
"""Wire codec for ``EditionListing`` (2 data words, 12 pointers)."""


def _write_listing_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["listings"]), 2, 12)
    for item, elem in zip(items, v["listings"], strict=True):
        _edition_listing_codec.write(item, elem, caps)
    if v.get("cursor") is not None:
        s.set_text(1, v["cursor"])


def _read_listing_page(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "listings": [_edition_listing_codec.read(item, caps) for item in s.get_struct_list(0, 2, 12)],
    }
    cursor = s.get_text(1)
    if not (cursor == ""):
        out["cursor"] = cursor
    return out


_listing_page_codec = _Codec(0, 2, _write_listing_page, _read_listing_page)
"""Wire codec for ``ListingPage`` (0 data words, 2 pointers)."""


def _write_listing_page_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _listing_page_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ListingPageReply union member: {kind}")


def _read_listing_page_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _listing_page_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ListingPageReply union member: {disc}")


_listing_page_reply_codec = _Codec(1, 1, _write_listing_page_reply, _read_listing_page_reply)
"""Wire codec for ``ListingPageReply`` (1 data words, 1 pointers)."""


def _write_store_search(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["query"])
    if v.get("forPatron") is not None:
        s.set_text(1, v["forPatron"])
    if v.get("cursor") is not None:
        s.set_text(2, v["cursor"])
    if v.get("limit") is not None:
        s.set_u32(0, v["limit"])


def _read_store_search(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "query": s.get_text(0),
    }
    for_patron = s.get_text(1)
    if not (for_patron == ""):
        out["forPatron"] = for_patron
    cursor = s.get_text(2)
    if not (cursor == ""):
        out["cursor"] = cursor
    limit = s.get_u32(0)
    if not (limit == 0):
        out["limit"] = limit
    return out


_store_search_codec = _Codec(1, 3, _write_store_search, _read_store_search)
"""Wire codec for ``StoreSearch`` (1 data words, 3 pointers)."""


def _write_store_listing(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["pluginKey"])
    s.set_text(1, v["productId"])


def _read_store_listing(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "pluginKey": s.get_text(0),
        "productId": s.get_text(1),
    }


_store_listing_codec = _Codec(0, 2, _write_store_listing, _read_store_listing)
"""Wire codec for ``StoreListing`` (0 data words, 2 pointers)."""


def _write_store_book(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("workId") is not None:
        s.set_text(0, v["workId"])
    s.set_text(1, v["title"])
    if v.get("authors") is not None:
        s.set_text(2, v["authors"])
    if v.get("narrators") is not None:
        s.set_text(3, v["narrators"])
    if v.get("series") is not None:
        s.set_text(4, v["series"])
    if v.get("seriesPosition") is not None:
        s.set_text(5, v["seriesPosition"])
    if v.get("asin") is not None:
        s.set_text(6, v["asin"])
    if v.get("isbn") is not None:
        s.set_text(7, v["isbn"])
    if v.get("lengthMinutes") is not None:
        s.set_u64(0, v["lengthMinutes"])
    items = s.init_struct_list(8, len(v["listings"]), 0, 2)
    for item, elem in zip(items, v["listings"], strict=True):
        _store_listing_codec.write(item, elem, caps)


def _read_store_book(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "title": s.get_text(1),
        "listings": [_store_listing_codec.read(item, caps) for item in s.get_struct_list(8, 0, 2)],
    }
    work_id = s.get_text(0)
    if not (work_id == ""):
        out["workId"] = work_id
    authors = s.get_text(2)
    if not (authors == ""):
        out["authors"] = authors
    narrators = s.get_text(3)
    if not (narrators == ""):
        out["narrators"] = narrators
    series = s.get_text(4)
    if not (series == ""):
        out["series"] = series
    series_position = s.get_text(5)
    if not (series_position == ""):
        out["seriesPosition"] = series_position
    asin = s.get_text(6)
    if not (asin == ""):
        out["asin"] = asin
    isbn = s.get_text(7)
    if not (isbn == ""):
        out["isbn"] = isbn
    length_minutes = s.get_u64(0)
    if not (length_minutes == 0):
        out["lengthMinutes"] = length_minutes
    return out


_store_book_codec = _Codec(1, 9, _write_store_book, _read_store_book)
"""Wire codec for ``StoreBook`` (1 data words, 9 pointers)."""


def _write_store_book_page(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["books"]), 1, 9)
    for item, elem in zip(items, v["books"], strict=True):
        _store_book_codec.write(item, elem, caps)
    if v.get("cursor") is not None:
        s.set_text(1, v["cursor"])


def _read_store_book_page(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "books": [_store_book_codec.read(item, caps) for item in s.get_struct_list(0, 1, 9)],
    }
    cursor = s.get_text(1)
    if not (cursor == ""):
        out["cursor"] = cursor
    return out


_store_book_page_codec = _Codec(0, 2, _write_store_book_page, _read_store_book_page)
"""Wire codec for ``StoreBookPage`` (0 data words, 2 pointers)."""


def _write_store_book_page_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _store_book_page_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown StoreBookPageReply union member: {kind}")


def _read_store_book_page_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _store_book_page_codec.read(s.get_struct(0, 0, 2), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown StoreBookPageReply union member: {disc}")


_store_book_page_reply_codec = _Codec(1, 1, _write_store_book_page_reply, _read_store_book_page_reply)
"""Wire codec for ``StoreBookPageReply`` (1 data words, 1 pointers)."""


def _write_shelf_info(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["shelfId"])
    s.set_text(1, v["title"])
    s.set_u32(0, v["books"])


def _read_shelf_info(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "shelfId": s.get_text(0),
        "title": s.get_text(1),
        "books": s.get_u32(0),
    }


_shelf_info_codec = _Codec(1, 2, _write_shelf_info, _read_shelf_info)
"""Wire codec for ``ShelfInfo`` (1 data words, 2 pointers)."""


def _write_shelf_list(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["shelves"]), 1, 2)
    for item, elem in zip(items, v["shelves"], strict=True):
        _shelf_info_codec.write(item, elem, caps)


def _read_shelf_list(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "shelves": [_shelf_info_codec.read(item, caps) for item in s.get_struct_list(0, 1, 2)],
    }


_shelf_list_codec = _Codec(0, 1, _write_shelf_list, _read_shelf_list)
"""Wire codec for ``ShelfList`` (0 data words, 1 pointers)."""


def _write_shelf_list_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _shelf_list_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ShelfListReply union member: {kind}")


def _read_shelf_list_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _shelf_list_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ShelfListReply union member: {disc}")


_shelf_list_reply_codec = _Codec(1, 1, _write_shelf_list_reply, _read_shelf_list_reply)
"""Wire codec for ``ShelfListReply`` (1 data words, 1 pointers)."""


def _write_shelf_query(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["patronId"])
    s.set_text(1, v["shelfId"])
    if v.get("cursor") is not None:
        s.set_text(2, v["cursor"])
    if v.get("limit") is not None:
        s.set_u32(0, v["limit"])


def _read_shelf_query(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "patronId": s.get_text(0),
        "shelfId": s.get_text(1),
    }
    cursor = s.get_text(2)
    if not (cursor == ""):
        out["cursor"] = cursor
    limit = s.get_u32(0)
    if not (limit == 0):
        out["limit"] = limit
    return out


_shelf_query_codec = _Codec(1, 3, _write_shelf_query, _read_shelf_query)
"""Wire codec for ``ShelfQuery`` (1 data words, 3 pointers)."""


def _write_match_book(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("asin") is not None:
        s.set_text(0, v["asin"])
    if v.get("isbn") is not None:
        s.set_text(1, v["isbn"])
    s.set_text(2, v["title"])
    if v.get("authors") is not None:
        s.set_text(3, v["authors"])
    if v.get("series") is not None:
        s.set_text(4, v["series"])
    if v.get("genres") is not None:
        s.set_text(5, v["genres"])
    if v.get("description") is not None:
        s.set_text(6, v["description"])
    if v.get("format") is not None:
        s.set_text(7, v["format"])


def _read_match_book(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "title": s.get_text(2),
    }
    asin = s.get_text(0)
    if not (asin == ""):
        out["asin"] = asin
    isbn = s.get_text(1)
    if not (isbn == ""):
        out["isbn"] = isbn
    authors = s.get_text(3)
    if not (authors == ""):
        out["authors"] = authors
    series = s.get_text(4)
    if not (series == ""):
        out["series"] = series
    genres = s.get_text(5)
    if not (genres == ""):
        out["genres"] = genres
    description = s.get_text(6)
    if not (description == ""):
        out["description"] = description
    format = s.get_text(7)
    if not (format == ""):
        out["format"] = format
    return out


_match_book_codec = _Codec(0, 8, _write_match_book, _read_match_book)
"""Wire codec for ``MatchBook`` (0 data words, 8 pointers)."""


def _write_match_query(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["patronId"])
    items = s.init_struct_list(1, len(v["books"]), 0, 8)
    for item, elem in zip(items, v["books"], strict=True):
        _match_book_codec.write(item, elem, caps)
    s.set_bool(0, v["withOffers"])
    if v.get("radarLimit") is not None:
        s.set_u32(1, v["radarLimit"])


def _read_match_query(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "patronId": s.get_text(0),
        "books": [_match_book_codec.read(item, caps) for item in s.get_struct_list(1, 0, 8)],
        "withOffers": s.get_bool(0),
    }
    radar_limit = s.get_u32(1)
    if not (radar_limit == 0):
        out["radarLimit"] = radar_limit
    return out


_match_query_codec = _Codec(1, 2, _write_match_query, _read_match_query)
"""Wire codec for ``MatchQuery`` (1 data words, 2 pointers)."""


def _write_book_offer(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["pluginKey"])
    s.set_u32(0, v["priceCents"])
    s.set_text(1, v["currency"])
    if v.get("url") is not None:
        s.set_text(2, v["url"])
    if v.get("audience") is not None:
        s.set_text(3, v["audience"])
    if v.get("credits") is not None:
        s.set_u32(1, v["credits"])
    if v.get("observedAt") is not None:
        s.set_text(4, v["observedAt"])


def _read_book_offer(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "pluginKey": s.get_text(0),
        "priceCents": s.get_u32(0),
        "currency": s.get_text(1),
    }
    url = s.get_text(2)
    if not (url == ""):
        out["url"] = url
    audience = s.get_text(3)
    if not (audience == ""):
        out["audience"] = audience
    credits = s.get_u32(1)
    if not (credits == 0):
        out["credits"] = credits
    observed_at = s.get_text(4)
    if not (observed_at == ""):
        out["observedAt"] = observed_at
    return out


_book_offer_codec = _Codec(1, 5, _write_book_offer, _read_book_offer)
"""Wire codec for ``BookOffer`` (1 data words, 5 pointers)."""


def _write_book_match(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["known"])
    s.set_u32(1, v["percent"])
    s.set_bool(1, v["held"])
    items = s.init_struct_list(0, len(v["offers"]), 1, 5)
    for item, elem in zip(items, v["offers"], strict=True):
        _book_offer_codec.write(item, elem, caps)
    if v.get("sampleUrl") is not None:
        s.set_text(1, v["sampleUrl"])
    if v.get("libraryUrl") is not None:
        s.set_text(2, v["libraryUrl"])
    if v.get("discoverUrl") is not None:
        s.set_text(3, v["discoverUrl"])
    items = s.init_struct_list(4, len(v["radar"]), 1, 1)
    for item, elem in zip(items, v["radar"], strict=True):
        _book_radar_axis_codec.write(item, elem, caps)


def _read_book_match(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "known": s.get_bool(0),
        "percent": s.get_u32(1),
        "held": s.get_bool(1),
        "offers": [_book_offer_codec.read(item, caps) for item in s.get_struct_list(0, 1, 5)],
        "radar": [_book_radar_axis_codec.read(item, caps) for item in s.get_struct_list(4, 1, 1)],
    }
    sample_url = s.get_text(1)
    if not (sample_url == ""):
        out["sampleUrl"] = sample_url
    library_url = s.get_text(2)
    if not (library_url == ""):
        out["libraryUrl"] = library_url
    discover_url = s.get_text(3)
    if not (discover_url == ""):
        out["discoverUrl"] = discover_url
    return out


_book_match_codec = _Codec(1, 5, _write_book_match, _read_book_match)
"""Wire codec for ``BookMatch`` (1 data words, 5 pointers)."""


def _write_book_matches(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["books"]), 1, 5)
    for item, elem in zip(items, v["books"], strict=True):
        _book_match_codec.write(item, elem, caps)


def _read_book_matches(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "books": [_book_match_codec.read(item, caps) for item in s.get_struct_list(0, 1, 5)],
    }


_book_matches_codec = _Codec(0, 1, _write_book_matches, _read_book_matches)
"""Wire codec for ``BookMatches`` (0 data words, 1 pointers)."""


def _write_book_matches_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _book_matches_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown BookMatchesReply union member: {kind}")


def _read_book_matches_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _book_matches_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown BookMatchesReply union member: {disc}")


_book_matches_reply_codec = _Codec(1, 1, _write_book_matches_reply, _read_book_matches_reply)
"""Wire codec for ``BookMatchesReply`` (1 data words, 1 pointers)."""


def _write_book_radar_axis(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_u32(0, v["share"])
    s.set_u32(1, v["bookShare"])


def _read_book_radar_axis(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "share": s.get_u32(0),
        "bookShare": s.get_u32(1),
    }


_book_radar_axis_codec = _Codec(1, 1, _write_book_radar_axis, _read_book_radar_axis)
"""Wire codec for ``BookRadarAxis`` (1 data words, 1 pointers)."""


def _write_fetched_stream(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_u16(0, _ord(A.FETCHED_FILE_ROLES, v["role"], "FetchedFileRole"))
    if v.get("contentType") is not None:
        s.set_text(1, v["contentType"])
    if v.get("title") is not None:
        s.set_text(2, v["title"])
    if v.get("durationMs") is not None:
        s.set_u64(1, v["durationMs"])
    if v.get("size") is not None:
        s.set_u64(2, v["size"])
    s.set_u64(3, v["startOffset"])
    if v.get("body") is not None:
        if v["body"] is not None:
            s.set_cap(3, caps.export_cap(v["body"]))
    if v.get("validator") is not None:
        s.set_text(4, v["validator"])


def _read_fetched_stream(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "key": s.get_text(0),
        "role": _from_ord(A.FETCHED_FILE_ROLES, s.get_u16(0), "FetchedFileRole"),
        "startOffset": s.get_u64(3),
    }
    content_type = s.get_text(1)
    if not (content_type == ""):
        out["contentType"] = content_type
    title = s.get_text(2)
    if not (title == ""):
        out["title"] = title
    duration_ms = s.get_u64(1)
    if not (duration_ms == 0):
        out["durationMs"] = duration_ms
    size = s.get_u64(2)
    if not (size == 0):
        out["size"] = size
    body = caps.import_cap(s.get_cap_index(3))
    if not (body is None):
        out["body"] = body
    validator = s.get_text(4)
    if not (validator == ""):
        out["validator"] = validator
    return out


_fetched_stream_codec = _Codec(4, 5, _write_fetched_stream, _read_fetched_stream)
"""Wire codec for ``FetchedStream`` (4 data words, 5 pointers)."""


def _write_plain_fetch(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u16(0, _ord(A.MEDIA_KINDS, v["mediaKind"], "MediaKind"))
    items = s.init_struct_list(0, len(v["files"]), 4, 5)
    for item, elem in zip(items, v["files"], strict=True):
        _fetched_stream_codec.write(item, elem, caps)
    items = s.init_struct_list(1, len(v["chapters"]), 1, 1)
    for item, elem in zip(items, v["chapters"], strict=True):
        _chapter_marker_codec.write(item, elem, caps)
    if v.get("pdfUrl") is not None:
        s.set_text(2, v["pdfUrl"])
    if v.get("refreshedCredentials") is not None:
        s.set_data(3, v["refreshedCredentials"])
    s.set_u16(1, _ord(A.CHAPTER_KINDS, v["chapterKind"], "ChapterKind"))
    if v.get("leadInCutMs") is not None:
        s.set_u64(1, v["leadInCutMs"])
    if v.get("tailCutMs") is not None:
        s.set_u64(2, v["tailCutMs"])


def _read_plain_fetch(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "mediaKind": _from_ord(A.MEDIA_KINDS, s.get_u16(0), "MediaKind"),
        "files": [_fetched_stream_codec.read(item, caps) for item in s.get_struct_list(0, 4, 5)],
        "chapters": [_chapter_marker_codec.read(item, caps) for item in s.get_struct_list(1, 1, 1)],
        "chapterKind": _from_ord(A.CHAPTER_KINDS, s.get_u16(1), "ChapterKind"),
    }
    pdf_url = s.get_text(2)
    if not (pdf_url == ""):
        out["pdfUrl"] = pdf_url
    refreshed_credentials = s.get_data(3)
    if not (len(refreshed_credentials) == 0):
        out["refreshedCredentials"] = refreshed_credentials
    lead_in_cut_ms = s.get_u64(1)
    if not (lead_in_cut_ms == 0):
        out["leadInCutMs"] = lead_in_cut_ms
    tail_cut_ms = s.get_u64(2)
    if not (tail_cut_ms == 0):
        out["tailCutMs"] = tail_cut_ms
    return out


_plain_fetch_codec = _Codec(3, 4, _write_plain_fetch, _read_plain_fetch)
"""Wire codec for ``PlainFetch`` (3 data words, 4 pointers)."""


def _write_fetch_title_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _plain_fetch_codec.write(s.init_struct(0, 3, 4), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown FetchTitleReply union member: {kind}")


def _read_fetch_title_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _plain_fetch_codec.read(s.get_struct(0, 3, 4), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown FetchTitleReply union member: {disc}")


_fetch_title_reply_codec = _Codec(1, 1, _write_fetch_title_reply, _read_fetch_title_reply)
"""Wire codec for ``FetchTitleReply`` (1 data words, 1 pointers)."""


def _write_db_value(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "null":
        s.set_u16(1, 0)
        s.set_u16(0, _ord(A.DB_TYPES, v["value"], "DbType"))
    elif kind == "boolean":
        s.set_u16(1, 1)
        s.set_bool(0, v["value"])
    elif kind == "int64":
        s.set_u16(1, 2)
        s.set_i64(1, v["value"])
    elif kind == "float64":
        s.set_u16(1, 3)
        s.set_f64(1, v["value"])
    elif kind == "text":
        s.set_u16(1, 4)
        s.set_text(0, v["value"])
    elif kind == "bytes":
        s.set_u16(1, 5)
        s.set_data(0, v["value"])
    else:
        raise ValueError(f"unknown DbValue union member: {kind}")


def _read_db_value(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(1)
    if disc == 0:
        return {"kind": "null", "value": _from_ord(A.DB_TYPES, s.get_u16(0), "DbType")}
    elif disc == 1:
        return {"kind": "boolean", "value": s.get_bool(0)}
    elif disc == 2:
        return {"kind": "int64", "value": s.get_i64(1)}
    elif disc == 3:
        return {"kind": "float64", "value": s.get_f64(1)}
    elif disc == 4:
        return {"kind": "text", "value": s.get_text(0)}
    elif disc == 5:
        return {"kind": "bytes", "value": s.get_data(0)}
    raise ValueError(f"unknown DbValue union member: {disc}")


_db_value_codec = _Codec(2, 1, _write_db_value, _read_db_value)
"""Wire codec for ``DbValue`` (2 data words, 1 pointers)."""


def _write_db_column(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_u16(0, _ord(A.DB_TYPES, v["dbType"], "DbType"))


def _read_db_column(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "dbType": _from_ord(A.DB_TYPES, s.get_u16(0), "DbType"),
    }


_db_column_codec = _Codec(1, 1, _write_db_column, _read_db_column)
"""Wire codec for ``DbColumn`` (1 data words, 1 pointers)."""


def _write_db_row(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["values"]), 2, 1)
    for item, elem in zip(items, v["values"], strict=True):
        _db_value_codec.write(item, elem, caps)


def _read_db_row(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "values": [_db_value_codec.read(item, caps) for item in s.get_struct_list(0, 2, 1)],
    }


_db_row_codec = _Codec(0, 1, _write_db_row, _read_db_row)
"""Wire codec for ``DbRow`` (0 data words, 1 pointers)."""


def _write_db_statement(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["sql"])
    items = s.init_struct_list(1, len(v["parameters"]), 2, 1)
    for item, elem in zip(items, v["parameters"], strict=True):
        _db_value_codec.write(item, elem, caps)
    s.set_u16(0, _ord(A.DB_STATEMENT_KINDS, v["kind"], "DbStatementKind"))
    s.set_u32(1, v["maxRows"])
    s.set_u16(1, _ord(A.DB_RESULT_SELECTIONS, v["resultSelection"], "DbResultSelection"))
    items = s.init_struct_list(2, len(v["parameterSets"]), 0, 1)
    for item, elem in zip(items, v["parameterSets"], strict=True):
        _db_parameter_set_codec.write(item, elem, caps)


def _read_db_statement(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "sql": s.get_text(0),
        "parameters": [_db_value_codec.read(item, caps) for item in s.get_struct_list(1, 2, 1)],
        "kind": _from_ord(A.DB_STATEMENT_KINDS, s.get_u16(0), "DbStatementKind"),
        "maxRows": s.get_u32(1),
        "resultSelection": _from_ord(A.DB_RESULT_SELECTIONS, s.get_u16(1), "DbResultSelection"),
        "parameterSets": [_db_parameter_set_codec.read(item, caps) for item in s.get_struct_list(2, 0, 1)],
    }


_db_statement_codec = _Codec(1, 3, _write_db_statement, _read_db_statement)
"""Wire codec for ``DbStatement`` (1 data words, 3 pointers)."""


def _write_db_parameter_set(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["values"]), 2, 1)
    for item, elem in zip(items, v["values"], strict=True):
        _db_value_codec.write(item, elem, caps)


def _read_db_parameter_set(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "values": [_db_value_codec.read(item, caps) for item in s.get_struct_list(0, 2, 1)],
    }


_db_parameter_set_codec = _Codec(0, 1, _write_db_parameter_set, _read_db_parameter_set)
"""Wire codec for ``DbParameterSet`` (0 data words, 1 pointers)."""


def _write_execute_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["operationId"])
    s.set_text(1, v["requestHash"])
    items = s.init_struct_list(2, len(v["statements"]), 1, 3)
    for item, elem in zip(items, v["statements"], strict=True):
        _db_statement_codec.write(item, elem, caps)
    s.set_u64(0, v["deadlineUnixMs"])


def _read_execute_request(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "operationId": s.get_text(0),
        "requestHash": s.get_text(1),
        "statements": [_db_statement_codec.read(item, caps) for item in s.get_struct_list(2, 1, 3)],
        "deadlineUnixMs": s.get_u64(0),
    }


_execute_request_codec = _Codec(1, 3, _write_execute_request, _read_execute_request)
"""Wire codec for ``ExecuteRequest`` (1 data words, 3 pointers)."""


def _write_sql_span(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["start"])
    s.set_u32(1, v["end"])


def _read_sql_span(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "start": s.get_u32(0),
        "end": s.get_u32(1),
    }


_sql_span_codec = _Codec(1, 0, _write_sql_span, _read_sql_span)
"""Wire codec for ``SqlSpan`` (1 data words, 0 pointers)."""


def _write_text_collate_site(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("span") is not None:
        _sql_span_codec.write(s.init_struct(0, 1, 0), v["span"], caps)


def _read_text_collate_site(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "span": _sql_span_codec.read(s.get_struct(0, 1, 0), caps),
    }


_text_collate_site_codec = _Codec(0, 1, _write_text_collate_site, _read_text_collate_site)
"""Wire codec for ``TextCollateSite`` (0 data words, 1 pointers)."""


def _write_integer_arith_site(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("full") is not None:
        _sql_span_codec.write(s.init_struct(0, 1, 0), v["full"], caps)
    if v.get("lhs") is not None:
        _sql_span_codec.write(s.init_struct(1, 1, 0), v["lhs"], caps)
    if v.get("rhs") is not None:
        _sql_span_codec.write(s.init_struct(2, 1, 0), v["rhs"], caps)
    s.set_u16(0, _ord(A.INTEGER_ARITH_KINDS, v["kind"], "IntegerArithKind"))


def _read_integer_arith_site(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "full": _sql_span_codec.read(s.get_struct(0, 1, 0), caps),
        "lhs": _sql_span_codec.read(s.get_struct(1, 1, 0), caps),
        "rhs": _sql_span_codec.read(s.get_struct(2, 1, 0), caps),
        "kind": _from_ord(A.INTEGER_ARITH_KINDS, s.get_u16(0), "IntegerArithKind"),
    }


_integer_arith_site_codec = _Codec(1, 3, _write_integer_arith_site, _read_integer_arith_site)
"""Wire codec for ``IntegerArithSite`` (1 data words, 3 pointers)."""


def _write_physical_access(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["table"])
    s.set_text(1, v["column"])


def _read_physical_access(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "table": s.get_text(0),
        "column": s.get_text(1),
    }


_physical_access_codec = _Codec(0, 2, _write_physical_access, _read_physical_access)
"""Wire codec for ``PhysicalAccess`` (0 data words, 2 pointers)."""


def _write_resolved_assignment(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["table"])
    s.set_text(1, v["column"])
    s.set_u16(0, _ord(A.RESOLVED_SQL_TYPES, v["dest"], "ResolvedSqlType"))
    s.set_u16(1, _ord(A.RESOLVED_SQL_TYPES, v["source"], "ResolvedSqlType"))


def _read_resolved_assignment(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "table": s.get_text(0),
        "column": s.get_text(1),
        "dest": _from_ord(A.RESOLVED_SQL_TYPES, s.get_u16(0), "ResolvedSqlType"),
        "source": _from_ord(A.RESOLVED_SQL_TYPES, s.get_u16(1), "ResolvedSqlType"),
    }


_resolved_assignment_codec = _Codec(1, 2, _write_resolved_assignment, _read_resolved_assignment)
"""Wire codec for ``ResolvedAssignment`` (1 data words, 2 pointers)."""


def _write_named_sql_type(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])
    s.set_u16(0, _ord(A.RESOLVED_SQL_TYPES, v["sqlType"], "ResolvedSqlType"))


def _read_named_sql_type(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
        "sqlType": _from_ord(A.RESOLVED_SQL_TYPES, s.get_u16(0), "ResolvedSqlType"),
    }


_named_sql_type_codec = _Codec(1, 1, _write_named_sql_type, _read_named_sql_type)
"""Wire codec for ``NamedSqlType`` (1 data words, 1 pointers)."""


def _write_column_reference(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["refTable"])
    s.set_text_list(1, v["refColumns"])


def _read_column_reference(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "refTable": s.get_text(0),
        "refColumns": s.get_text_list(1),
    }


_column_reference_codec = _Codec(0, 2, _write_column_reference, _read_column_reference)
"""Wire codec for ``ColumnReference`` (0 data words, 2 pointers)."""


def _write_optional_column_reference(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "none":
        s.set_u16(0, 0)
    elif kind == "some":
        s.set_u16(0, 1)
        _column_reference_codec.write(s.init_struct(0, 0, 2), v["value"], caps)
    else:
        raise ValueError(f"unknown OptionalColumnReference union member: {kind}")


def _read_optional_column_reference(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "none"}
    elif disc == 1:
        return {"kind": "some", "value": _column_reference_codec.read(s.get_struct(0, 0, 2), caps)}
    raise ValueError(f"unknown OptionalColumnReference union member: {disc}")


_optional_column_reference_codec = _Codec(1, 1, _write_optional_column_reference, _read_optional_column_reference)
"""Wire codec for ``OptionalColumnReference`` (1 data words, 1 pointers)."""


def _write_foreign_key_constraint(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["columns"])
    s.set_text(1, v["refTable"])
    s.set_text_list(2, v["refColumns"])


def _read_foreign_key_constraint(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "columns": s.get_text_list(0),
        "refTable": s.get_text(1),
        "refColumns": s.get_text_list(2),
    }


_foreign_key_constraint_codec = _Codec(0, 3, _write_foreign_key_constraint, _read_foreign_key_constraint)
"""Wire codec for ``ForeignKeyConstraint`` (0 data words, 3 pointers)."""


def _write_table_constraint(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "primaryKey":
        s.set_u16(0, 0)
        s.set_text_list(0, v["value"])
    elif kind == "unique":
        s.set_u16(0, 1)
        s.set_text_list(0, v["value"])
    elif kind == "check":
        s.set_u16(0, 2)
        s.set_text(0, v["value"])
    elif kind == "foreignKey":
        s.set_u16(0, 3)
        _foreign_key_constraint_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown TableConstraint union member: {kind}")


def _read_table_constraint(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "primaryKey", "value": s.get_text_list(0)}
    elif disc == 1:
        return {"kind": "unique", "value": s.get_text_list(0)}
    elif disc == 2:
        return {"kind": "check", "value": s.get_text(0)}
    elif disc == 3:
        return {"kind": "foreignKey", "value": _foreign_key_constraint_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown TableConstraint union member: {disc}")


_table_constraint_codec = _Codec(1, 1, _write_table_constraint, _read_table_constraint)
"""Wire codec for ``TableConstraint`` (1 data words, 1 pointers)."""


def _write_create_table_schema(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["table"])
    items = s.init_struct_list(1, len(v["columns"]), 1, 1)
    for item, elem in zip(items, v["columns"], strict=True):
        _named_sql_type_codec.write(item, elem, caps)
    s.set_text(2, v["identityColumn"])
    s.set_bool_list(3, v["columnNotNull"])
    s.set_bool_list(4, v["columnUnique"])
    s.set_bool_list(5, v["columnPrimaryKey"])
    s.set_text_list(6, v["columnDefaults"])
    s.set_text_list(7, v["columnChecks"])
    items = s.init_struct_list(8, len(v["columnReferences"]), 1, 1)
    for item, elem in zip(items, v["columnReferences"], strict=True):
        _optional_column_reference_codec.write(item, elem, caps)
    items = s.init_struct_list(9, len(v["tableConstraints"]), 1, 1)
    for item, elem in zip(items, v["tableConstraints"], strict=True):
        _table_constraint_codec.write(item, elem, caps)


def _read_create_table_schema(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "table": s.get_text(0),
        "columns": [_named_sql_type_codec.read(item, caps) for item in s.get_struct_list(1, 1, 1)],
        "identityColumn": s.get_text(2),
        "columnNotNull": s.get_bool_list(3),
        "columnUnique": s.get_bool_list(4),
        "columnPrimaryKey": s.get_bool_list(5),
        "columnDefaults": s.get_text_list(6),
        "columnChecks": s.get_text_list(7),
        "columnReferences": [_optional_column_reference_codec.read(item, caps) for item in s.get_struct_list(8, 1, 1)],
        "tableConstraints": [_table_constraint_codec.read(item, caps) for item in s.get_struct_list(9, 1, 1)],
    }


_create_table_schema_codec = _Codec(0, 10, _write_create_table_schema, _read_create_table_schema)
"""Wire codec for ``CreateTableSchema`` (0 data words, 10 pointers)."""


def _write_schema_create(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("schema") is not None:
        _create_table_schema_codec.write(s.init_struct(0, 0, 10), v["schema"], caps)
    s.set_text(1, v["fingerprint"])
    s.set_bool(0, v["noop"])


def _read_schema_create(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "schema": _create_table_schema_codec.read(s.get_struct(0, 0, 10), caps),
        "fingerprint": s.get_text(1),
        "noop": s.get_bool(0),
    }


_schema_create_codec = _Codec(1, 2, _write_schema_create, _read_schema_create)
"""Wire codec for ``SchemaCreate`` (1 data words, 2 pointers)."""


def _write_schema_action(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "none":
        s.set_u16(0, 0)
    elif kind == "create":
        s.set_u16(0, 1)
        _schema_create_codec.write(s.init_struct(0, 1, 2), v["value"], caps)
    elif kind == "drop":
        s.set_u16(0, 2)
        s.set_text(0, v["value"])
    else:
        raise ValueError(f"unknown SchemaAction union member: {kind}")


def _read_schema_action(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "none"}
    elif disc == 1:
        return {"kind": "create", "value": _schema_create_codec.read(s.get_struct(0, 1, 2), caps)}
    elif disc == 2:
        return {"kind": "drop", "value": s.get_text(0)}
    raise ValueError(f"unknown SchemaAction union member: {disc}")


_schema_action_codec = _Codec(1, 1, _write_schema_action, _read_schema_action)
"""Wire codec for ``SchemaAction`` (1 data words, 1 pointers)."""


def _write_resolved_statement(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["statementHash"])
    items = s.init_struct_list(1, len(v["outputColumns"]), 1, 1)
    for item, elem in zip(items, v["outputColumns"], strict=True):
        _named_sql_type_codec.write(item, elem, caps)
    items = s.init_struct_list(2, len(v["physicalAccesses"]), 0, 2)
    for item, elem in zip(items, v["physicalAccesses"], strict=True):
        _physical_access_codec.write(item, elem, caps)
    items = s.init_struct_list(3, len(v["assignments"]), 1, 2)
    for item, elem in zip(items, v["assignments"], strict=True):
        _resolved_assignment_codec.write(item, elem, caps)
    items = s.init_struct_list(4, len(v["textCollateSites"]), 0, 1)
    for item, elem in zip(items, v["textCollateSites"], strict=True):
        _text_collate_site_codec.write(item, elem, caps)
    items = s.init_struct_list(5, len(v["integerArithSites"]), 1, 3)
    for item, elem in zip(items, v["integerArithSites"], strict=True):
        _integer_arith_site_codec.write(item, elem, caps)
    s.set_text_list(6, v["functions"])
    if v.get("schemaAction") is not None:
        _schema_action_codec.write(s.init_struct(7, 1, 1), v["schemaAction"], caps)


def _read_resolved_statement(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "statementHash": s.get_text(0),
        "outputColumns": [_named_sql_type_codec.read(item, caps) for item in s.get_struct_list(1, 1, 1)],
        "physicalAccesses": [_physical_access_codec.read(item, caps) for item in s.get_struct_list(2, 0, 2)],
        "assignments": [_resolved_assignment_codec.read(item, caps) for item in s.get_struct_list(3, 1, 2)],
        "textCollateSites": [_text_collate_site_codec.read(item, caps) for item in s.get_struct_list(4, 0, 1)],
        "integerArithSites": [_integer_arith_site_codec.read(item, caps) for item in s.get_struct_list(5, 1, 3)],
        "functions": s.get_text_list(6),
        "schemaAction": _schema_action_codec.read(s.get_struct(7, 1, 1), caps),
    }


_resolved_statement_codec = _Codec(0, 8, _write_resolved_statement, _read_resolved_statement)
"""Wire codec for ``ResolvedStatement`` (0 data words, 8 pointers)."""


def _write_adapter_receipt(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["guestLen"])
    s.set_text(0, v["guestHash"])


def _read_adapter_receipt(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "guestLen": s.get_u32(0),
        "guestHash": s.get_text(0),
    }


_adapter_receipt_codec = _Codec(1, 1, _write_adapter_receipt, _read_adapter_receipt)
"""Wire codec for ``AdapterReceipt`` (1 data words, 1 pointers)."""


def _write_adapter_statement(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["sql"])
    items = s.init_struct_list(1, len(v["parameters"]), 2, 1)
    for item, elem in zip(items, v["parameters"], strict=True):
        _db_value_codec.write(item, elem, caps)
    s.set_u16(0, _ord(A.DB_STATEMENT_KINDS, v["kind"], "DbStatementKind"))
    s.set_u32(1, v["maxRows"])
    s.set_u16(1, _ord(A.DB_RESULT_SELECTIONS, v["resultSelection"], "DbResultSelection"))
    if v.get("proof") is not None:
        _resolved_statement_codec.write(s.init_struct(2, 0, 8), v["proof"], caps)
    items = s.init_struct_list(3, len(v["parameterSets"]), 0, 1)
    for item, elem in zip(items, v["parameterSets"], strict=True):
        _db_parameter_set_codec.write(item, elem, caps)


def _read_adapter_statement(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "sql": s.get_text(0),
        "parameters": [_db_value_codec.read(item, caps) for item in s.get_struct_list(1, 2, 1)],
        "kind": _from_ord(A.DB_STATEMENT_KINDS, s.get_u16(0), "DbStatementKind"),
        "maxRows": s.get_u32(1),
        "resultSelection": _from_ord(A.DB_RESULT_SELECTIONS, s.get_u16(1), "DbResultSelection"),
        "proof": _resolved_statement_codec.read(s.get_struct(2, 0, 8), caps),
        "parameterSets": [_db_parameter_set_codec.read(item, caps) for item in s.get_struct_list(3, 0, 1)],
    }


_adapter_statement_codec = _Codec(1, 4, _write_adapter_statement, _read_adapter_statement)
"""Wire codec for ``AdapterStatement`` (1 data words, 4 pointers)."""


def _write_adapter_execute_request(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["operationId"])
    s.set_text(1, v["requestHash"])
    items = s.init_struct_list(2, len(v["statements"]), 1, 4)
    for item, elem in zip(items, v["statements"], strict=True):
        _adapter_statement_codec.write(item, elem, caps)
    s.set_u64(0, v["deadlineUnixMs"])
    s.set_u16(4, _ord(A.ISOLATION_REQS, v["isolation"], "IsolationReq"))
    if v.get("receipt") is not None:
        _adapter_receipt_codec.write(s.init_struct(3, 1, 1), v["receipt"], caps)
    items = s.init_struct_list(4, len(v["commitNotices"]), 0, 2)
    for item, elem in zip(items, v["commitNotices"], strict=True):
        _db_commit_notice_codec.write(item, elem, caps)
    s.set_text_list(5, v["locks"])
    s.set_u32_list(6, v["skipLockedStatements"])


def _read_adapter_execute_request(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "operationId": s.get_text(0),
        "requestHash": s.get_text(1),
        "statements": [_adapter_statement_codec.read(item, caps) for item in s.get_struct_list(2, 1, 4)],
        "deadlineUnixMs": s.get_u64(0),
        "isolation": _from_ord(A.ISOLATION_REQS, s.get_u16(4), "IsolationReq"),
        "receipt": _adapter_receipt_codec.read(s.get_struct(3, 1, 1), caps),
        "commitNotices": [_db_commit_notice_codec.read(item, caps) for item in s.get_struct_list(4, 0, 2)],
        "locks": s.get_text_list(5),
        "skipLockedStatements": s.get_u32_list(6),
    }


_adapter_execute_request_codec = _Codec(2, 7, _write_adapter_execute_request, _read_adapter_execute_request)
"""Wire codec for ``AdapterExecuteRequest`` (2 data words, 7 pointers)."""


def _write_db_commit_notice(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["channel"])
    s.set_u32_list(1, v["statements"])


def _read_db_commit_notice(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "channel": s.get_text(0),
        "statements": s.get_u32_list(1),
    }


_db_commit_notice_codec = _Codec(0, 2, _write_db_commit_notice, _read_db_commit_notice)
"""Wire codec for ``DbCommitNotice`` (0 data words, 2 pointers)."""


def _write_db_subscription(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["id"])


def _read_db_subscription(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "id": s.get_text(0),
    }


_db_subscription_codec = _Codec(0, 1, _write_db_subscription, _read_db_subscription)
"""Wire codec for ``DbSubscription`` (0 data words, 1 pointers)."""


def _write_db_subscription_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _db_subscription_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown DbSubscriptionReply union member: {kind}")


def _read_db_subscription_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _db_subscription_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown DbSubscriptionReply union member: {disc}")


_db_subscription_reply_codec = _Codec(1, 1, _write_db_subscription_reply, _read_db_subscription_reply)
"""Wire codec for ``DbSubscriptionReply`` (1 data words, 1 pointers)."""


def _write_db_notifications(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["channels"])
    s.set_bool(0, v["resynced"])


def _read_db_notifications(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "channels": s.get_text_list(0),
        "resynced": s.get_bool(0),
    }


_db_notifications_codec = _Codec(1, 1, _write_db_notifications, _read_db_notifications)
"""Wire codec for ``DbNotifications`` (1 data words, 1 pointers)."""


def _write_db_notifications_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _db_notifications_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown DbNotificationsReply union member: {kind}")


def _read_db_notifications_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _db_notifications_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown DbNotificationsReply union member: {disc}")


_db_notifications_reply_codec = _Codec(1, 1, _write_db_notifications_reply, _read_db_notifications_reply)
"""Wire codec for ``DbNotificationsReply`` (1 data words, 1 pointers)."""


def _write_statement_result(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["rows"]), 0, 1)
    for item, elem in zip(items, v["rows"], strict=True):
        _db_row_codec.write(item, elem, caps)
    items = s.init_struct_list(1, len(v["columns"]), 1, 1)
    for item, elem in zip(items, v["columns"], strict=True):
        _db_column_codec.write(item, elem, caps)
    s.set_u64(0, v["rowsAffected"])


def _read_statement_result(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "rows": [_db_row_codec.read(item, caps) for item in s.get_struct_list(0, 0, 1)],
        "columns": [_db_column_codec.read(item, caps) for item in s.get_struct_list(1, 1, 1)],
        "rowsAffected": s.get_u64(0),
    }


_statement_result_codec = _Codec(1, 2, _write_statement_result, _read_statement_result)
"""Wire codec for ``StatementResult`` (1 data words, 2 pointers)."""


def _write_db_timing(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u64(0, v["attemptElapsedUs"])
    s.set_u64(1, v["dbExecutionUs"])
    s.set_text(0, v["dbTimingSource"])


def _read_db_timing(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "attemptElapsedUs": s.get_u64(0),
        "dbExecutionUs": s.get_u64(1),
        "dbTimingSource": s.get_text(0),
    }


_db_timing_codec = _Codec(2, 1, _write_db_timing, _read_db_timing)
"""Wire codec for ``DbTiming`` (2 data words, 1 pointers)."""


def _write_execute_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["operationId"])
    items = s.init_struct_list(1, len(v["statements"]), 1, 2)
    for item, elem in zip(items, v["statements"], strict=True):
        _statement_result_codec.write(item, elem, caps)
    if v.get("timing") is not None:
        _db_timing_codec.write(s.init_struct(2, 2, 1), v["timing"], caps)


def _read_execute_reply(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "operationId": s.get_text(0),
        "statements": [_statement_result_codec.read(item, caps) for item in s.get_struct_list(1, 1, 2)],
        "timing": _db_timing_codec.read(s.get_struct(2, 2, 1), caps),
    }


_execute_reply_codec = _Codec(0, 3, _write_execute_reply, _read_execute_reply)
"""Wire codec for ``ExecuteReply`` (0 data words, 3 pointers)."""


def _write_execute_result_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _execute_reply_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ExecuteResultReply union member: {kind}")


def _read_execute_result_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _execute_reply_codec.read(s.get_struct(0, 0, 3), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ExecuteResultReply union member: {disc}")


_execute_result_reply_codec = _Codec(1, 1, _write_execute_result_reply, _read_execute_result_reply)
"""Wire codec for ``ExecuteResultReply`` (1 data words, 1 pointers)."""


def _write_execute_stream_head(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["operationId"])
    s.set_u32(0, v["statementCount"])


def _read_execute_stream_head(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "operationId": s.get_text(0),
        "statementCount": s.get_u32(0),
    }


_execute_stream_head_codec = _Codec(1, 1, _write_execute_stream_head, _read_execute_stream_head)
"""Wire codec for ``ExecuteStreamHead`` (1 data words, 1 pointers)."""


def _write_execute_stream_statement(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["index"])
    items = s.init_struct_list(0, len(v["columns"]), 1, 1)
    for item, elem in zip(items, v["columns"], strict=True):
        _db_column_codec.write(item, elem, caps)
    s.set_u64(1, v["rowsAffected"])


def _read_execute_stream_statement(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "index": s.get_u32(0),
        "columns": [_db_column_codec.read(item, caps) for item in s.get_struct_list(0, 1, 1)],
        "rowsAffected": s.get_u64(1),
    }


_execute_stream_statement_codec = _Codec(2, 1, _write_execute_stream_statement, _read_execute_stream_statement)
"""Wire codec for ``ExecuteStreamStatement`` (2 data words, 1 pointers)."""


def _write_execute_stream_frame(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "head":
        s.set_u16(0, 0)
        _execute_stream_head_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "statement":
        s.set_u16(0, 1)
        _execute_stream_statement_codec.write(s.init_struct(0, 2, 1), v["value"], caps)
    elif kind == "rows":
        s.set_u16(0, 2)
        items = s.init_struct_list(0, len(v["value"]), 0, 1)
        for item, elem in zip(items, v["value"], strict=True):
            _db_row_codec.write(item, elem, caps)
    elif kind == "end":
        s.set_u16(0, 3)
        _db_timing_codec.write(s.init_struct(0, 2, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 4)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ExecuteStreamFrame union member: {kind}")


def _read_execute_stream_frame(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "head", "value": _execute_stream_head_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "statement", "value": _execute_stream_statement_codec.read(s.get_struct(0, 2, 1), caps)}
    elif disc == 2:
        return {"kind": "rows", "value": [_db_row_codec.read(item, caps) for item in s.get_struct_list(0, 0, 1)]}
    elif disc == 3:
        return {"kind": "end", "value": _db_timing_codec.read(s.get_struct(0, 2, 1), caps)}
    elif disc == 4:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ExecuteStreamFrame union member: {disc}")


_execute_stream_frame_codec = _Codec(1, 1, _write_execute_stream_frame, _read_execute_stream_frame)
"""Wire codec for ``ExecuteStreamFrame`` (1 data words, 1 pointers)."""


def _write_execute_stream_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "inline":
        s.set_u16(0, 0)
        s.set_data(0, v["value"])
    elif kind == "stream":
        s.set_u16(0, 1)
        if v["value"] is not None:
            s.set_cap(0, caps.export_cap(v["value"]))
    elif kind == "err":
        s.set_u16(0, 2)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown ExecuteStreamReply union member: {kind}")


def _read_execute_stream_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "inline", "value": s.get_data(0)}
    elif disc == 1:
        return {"kind": "stream", "value": caps.import_cap(s.get_cap_index(0))}
    elif disc == 2:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown ExecuteStreamReply union member: {disc}")


_execute_stream_reply_codec = _Codec(1, 1, _write_execute_stream_reply, _read_execute_stream_reply)
"""Wire codec for ``ExecuteStreamReply`` (1 data words, 1 pointers)."""


def _write_db_capabilities(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["sqlContractVersion"])
    s.set_bool(32, v["atomicBatch"])
    s.set_bool(33, v["returning"])
    s.set_bool(34, v["affectedRows"])
    s.set_bool(35, v["schemaMigrations"])
    s.set_bool(36, v["cancellation"])
    s.set_bool(37, v["timing"])
    s.set_u32(2, v["maxBinds"])
    s.set_u32(3, v["maxStatements"])
    s.set_u32(4, v["maxResultRows"])
    s.set_u32(5, v["maxPayloadBytes"])
    s.set_u32(6, v["maxResultBytes"])
    s.set_u32(7, v["maxCellBytes"])
    s.set_u32(8, v["maxRequestBytes"])
    s.set_u32(9, v["maxAtomicResultBytes"])
    s.set_bool(38, v["pluginDatabases"])
    s.set_u32(10, v["maxFunctionArgs"])
    s.set_u32(11, v["maxSchemaColumns"])
    s.set_u32(12, v["maxPatternBytes"])
    s.set_u32(13, v["maxLoweredStatementBytes"])
    s.set_bool(39, v["consistentBackupRead"])
    s.set_bool(40, v["atomicUnitRestore"])
    s.set_u32(14, v["maxStreamedResultBytes"])
    s.set_u32(15, v["maxStreamedResultRows"])
    s.set_bool(41, v["nativeSubscriptions"])
    s.set_u32(16, v["maxSessionHandles"])
    s.set_u32(17, v["maxTransactionMillis"])
    s.set_u32(18, v["maxSnapshotMillis"])
    s.set_u32(19, v["maxAdapterHandles"])
    s.set_u32(20, v["maxParameterSets"])
    s.set_bool(42, v["bulkInsert"])
    s.set_bool(43, v["nativeTransactionLocks"])
    s.set_bool(44, v["skipLockedClaims"])


def _read_db_capabilities(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "sqlContractVersion": s.get_u32(0),
        "atomicBatch": s.get_bool(32),
        "returning": s.get_bool(33),
        "affectedRows": s.get_bool(34),
        "schemaMigrations": s.get_bool(35),
        "cancellation": s.get_bool(36),
        "timing": s.get_bool(37),
        "maxBinds": s.get_u32(2),
        "maxStatements": s.get_u32(3),
        "maxResultRows": s.get_u32(4),
        "maxPayloadBytes": s.get_u32(5),
        "maxResultBytes": s.get_u32(6),
        "maxCellBytes": s.get_u32(7),
        "maxRequestBytes": s.get_u32(8),
        "maxAtomicResultBytes": s.get_u32(9),
        "pluginDatabases": s.get_bool(38),
        "maxFunctionArgs": s.get_u32(10),
        "maxSchemaColumns": s.get_u32(11),
        "maxPatternBytes": s.get_u32(12),
        "maxLoweredStatementBytes": s.get_u32(13),
        "consistentBackupRead": s.get_bool(39),
        "atomicUnitRestore": s.get_bool(40),
        "maxStreamedResultBytes": s.get_u32(14),
        "maxStreamedResultRows": s.get_u32(15),
        "nativeSubscriptions": s.get_bool(41),
        "maxSessionHandles": s.get_u32(16),
        "maxTransactionMillis": s.get_u32(17),
        "maxSnapshotMillis": s.get_u32(18),
        "maxAdapterHandles": s.get_u32(19),
        "maxParameterSets": s.get_u32(20),
        "bulkInsert": s.get_bool(42),
        "nativeTransactionLocks": s.get_bool(43),
        "skipLockedClaims": s.get_bool(44),
    }


_db_capabilities_codec = _Codec(11, 0, _write_db_capabilities, _read_db_capabilities)
"""Wire codec for ``DbCapabilities`` (11 data words, 0 pointers)."""


def _write_db_bootstrap_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _db_bootstrap_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown DbBootstrapReply union member: {kind}")


def _read_db_bootstrap_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _db_bootstrap_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown DbBootstrapReply union member: {disc}")


_db_bootstrap_reply_codec = _Codec(1, 1, _write_db_bootstrap_reply, _read_db_bootstrap_reply)
"""Wire codec for ``DbBootstrapReply`` (1 data words, 1 pointers)."""


def _write_db_bootstrap(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["engine"])


def _read_db_bootstrap(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "engine": s.get_text(0),
    }


_db_bootstrap_codec = _Codec(0, 1, _write_db_bootstrap, _read_db_bootstrap)
"""Wire codec for ``DbBootstrap`` (0 data words, 1 pointers)."""


def _write_db_capabilities_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _db_capabilities_codec.write(s.init_struct(0, 11, 0), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown DbCapabilitiesReply union member: {kind}")


def _read_db_capabilities_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _db_capabilities_codec.read(s.get_struct(0, 11, 0), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown DbCapabilitiesReply union member: {disc}")


_db_capabilities_reply_codec = _Codec(1, 1, _write_db_capabilities_reply, _read_db_capabilities_reply)
"""Wire codec for ``DbCapabilitiesReply`` (1 data words, 1 pointers)."""


def _write_identity_high_water(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["table"])
    s.set_i64(0, v["last"])


def _read_identity_high_water(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "table": s.get_text(0),
        "last": s.get_i64(0),
    }


_identity_high_water_codec = _Codec(1, 1, _write_identity_high_water, _read_identity_high_water)
"""Wire codec for ``IdentityHighWater`` (1 data words, 1 pointers)."""


def _write_identity_export_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        items = s.init_struct_list(0, len(v["value"]), 1, 1)
        for item, elem in zip(items, v["value"], strict=True):
            _identity_high_water_codec.write(item, elem, caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown IdentityExportReply union member: {kind}")


def _read_identity_export_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": [_identity_high_water_codec.read(item, caps) for item in s.get_struct_list(0, 1, 1)]}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown IdentityExportReply union member: {disc}")


_identity_export_reply_codec = _Codec(1, 1, _write_identity_export_reply, _read_identity_export_reply)
"""Wire codec for ``IdentityExportReply`` (1 data words, 1 pointers)."""


def _write_db_unit_handle(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["id"])
    s.set_bool(0, v["replacesInPlace"])


def _read_db_unit_handle(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "id": s.get_text(0),
        "replacesInPlace": s.get_bool(0),
    }


_db_unit_handle_codec = _Codec(1, 1, _write_db_unit_handle, _read_db_unit_handle)
"""Wire codec for ``DbUnitHandle`` (1 data words, 1 pointers)."""


def _write_db_unit_handle_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _db_unit_handle_codec.write(s.init_struct(0, 1, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown DbUnitHandleReply union member: {kind}")


def _read_db_unit_handle_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _db_unit_handle_codec.read(s.get_struct(0, 1, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown DbUnitHandleReply union member: {disc}")


_db_unit_handle_reply_codec = _Codec(1, 1, _write_db_unit_handle_reply, _read_db_unit_handle_reply)
"""Wire codec for ``DbUnitHandleReply`` (1 data words, 1 pointers)."""


def _write_staged_unit_commit(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["unitRef"])


def _read_staged_unit_commit(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "unitRef": s.get_text(0),
    }


_staged_unit_commit_codec = _Codec(0, 1, _write_staged_unit_commit, _read_staged_unit_commit)
"""Wire codec for ``StagedUnitCommit`` (0 data words, 1 pointers)."""


def _write_staged_unit_commit_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _staged_unit_commit_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown StagedUnitCommitReply union member: {kind}")


def _read_staged_unit_commit_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _staged_unit_commit_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown StagedUnitCommitReply union member: {disc}")


_staged_unit_commit_reply_codec = _Codec(1, 1, _write_staged_unit_commit_reply, _read_staged_unit_commit_reply)
"""Wire codec for ``StagedUnitCommitReply`` (1 data words, 1 pointers)."""


def _write_user_relations_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        s.set_text_list(0, v["value"])
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown UserRelationsReply union member: {kind}")


def _read_user_relations_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": s.get_text_list(0)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown UserRelationsReply union member: {disc}")


_user_relations_reply_codec = _Codec(1, 1, _write_user_relations_reply, _read_user_relations_reply)
"""Wire codec for ``UserRelationsReply`` (1 data words, 1 pointers)."""


def _write_plugin_migration_op(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "schema":
        s.set_u16(0, 0)
        s.set_text(0, v["value"])
    elif kind == "data":
        s.set_u16(0, 1)
        s.set_text(0, v["value"])
    else:
        raise ValueError(f"unknown PluginMigrationOp union member: {kind}")


def _read_plugin_migration_op(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "schema", "value": s.get_text(0)}
    elif disc == 1:
        return {"kind": "data", "value": s.get_text(0)}
    raise ValueError(f"unknown PluginMigrationOp union member: {disc}")


_plugin_migration_op_codec = _Codec(1, 1, _write_plugin_migration_op, _read_plugin_migration_op)
"""Wire codec for ``PluginMigrationOp`` (1 data words, 1 pointers)."""


def _write_plugin_migration(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["id"])
    items = s.init_struct_list(1, len(v["operations"]), 1, 1)
    for item, elem in zip(items, v["operations"], strict=True):
        _plugin_migration_op_codec.write(item, elem, caps)


def _read_plugin_migration(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "id": s.get_text(0),
        "operations": [_plugin_migration_op_codec.read(item, caps) for item in s.get_struct_list(1, 1, 1)],
    }


_plugin_migration_codec = _Codec(0, 2, _write_plugin_migration, _read_plugin_migration)
"""Wire codec for ``PluginMigration`` (0 data words, 2 pointers)."""


def _write_plugin_migrations_ok(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["migrations"]), 0, 2)
    for item, elem in zip(items, v["migrations"], strict=True):
        _plugin_migration_codec.write(item, elem, caps)


def _read_plugin_migrations_ok(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "migrations": [_plugin_migration_codec.read(item, caps) for item in s.get_struct_list(0, 0, 2)],
    }


_plugin_migrations_ok_codec = _Codec(0, 1, _write_plugin_migrations_ok, _read_plugin_migrations_ok)
"""Wire codec for ``PluginMigrationsOk`` (0 data words, 1 pointers)."""


def _write_plugin_migrations_reply(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    kind = v["kind"]
    if kind == "ok":
        s.set_u16(0, 0)
        _plugin_migrations_ok_codec.write(s.init_struct(0, 0, 1), v["value"], caps)
    elif kind == "err":
        s.set_u16(0, 1)
        _plugin_error_codec.write(s.init_struct(0, 0, 3), v["value"], caps)
    else:
        raise ValueError(f"unknown PluginMigrationsReply union member: {kind}")


def _read_plugin_migrations_reply(s: _StructReader, caps: _CapTable) -> Any:
    disc = s.get_u16(0)
    if disc == 0:
        return {"kind": "ok", "value": _plugin_migrations_ok_codec.read(s.get_struct(0, 0, 1), caps)}
    elif disc == 1:
        return {"kind": "err", "value": _plugin_error_codec.read(s.get_struct(0, 0, 3), caps)}
    raise ValueError(f"unknown PluginMigrationsReply union member: {disc}")


_plugin_migrations_reply_codec = _Codec(1, 1, _write_plugin_migrations_reply, _read_plugin_migrations_reply)
"""Wire codec for ``PluginMigrationsReply`` (1 data words, 1 pointers)."""


def _write_byte_source_pull_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["maxBytes"])


def _read_byte_source_pull_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "maxBytes": s.get_u32(0),
    }


_byte_source_pull_params_codec = _Codec(1, 0, _write_byte_source_pull_params, _read_byte_source_pull_params)
"""Wire codec for ``ByteSourcePullParams`` (1 data words, 0 pointers)."""


def _write_byte_source_pull_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _pull_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_byte_source_pull_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _pull_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_byte_source_pull_results_codec = _Codec(0, 1, _write_byte_source_pull_results, _read_byte_source_pull_results)
"""Wire codec for ``ByteSourcePullResults`` (0 data words, 1 pointers)."""


def _write_destination_head_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])


def _read_destination_head_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
    }


_destination_head_params_codec = _Codec(0, 1, _write_destination_head_params, _read_destination_head_params)
"""Wire codec for ``DestinationHeadParams`` (0 data words, 1 pointers)."""


def _write_destination_head_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _head_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_head_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _head_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_head_results_codec = _Codec(0, 1, _write_destination_head_results, _read_destination_head_results)
"""Wire codec for ``DestinationHeadResults`` (0 data words, 1 pointers)."""


def _write_destination_list_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("options") is not None:
        _list_options_codec.write(s.init_struct(0, 2, 2), v["options"], caps)


def _read_destination_list_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "options": _list_options_codec.read(s.get_struct(0, 2, 2), caps),
    }


_destination_list_params_codec = _Codec(0, 1, _write_destination_list_params, _read_destination_list_params)
"""Wire codec for ``DestinationListParams`` (0 data words, 1 pointers)."""


def _write_destination_list_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _list_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_list_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _list_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_list_results_codec = _Codec(0, 1, _write_destination_list_results, _read_destination_list_results)
"""Wire codec for ``DestinationListResults`` (0 data words, 1 pointers)."""


def _write_destination_get_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    if v.get("options") is not None:
        _read_options_codec.write(s.init_struct(1, 0, 1), v["options"], caps)


def _read_destination_get_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "options": _read_options_codec.read(s.get_struct(1, 0, 1), caps),
    }


_destination_get_params_codec = _Codec(0, 2, _write_destination_get_params, _read_destination_get_params)
"""Wire codec for ``DestinationGetParams`` (0 data words, 2 pointers)."""


def _write_destination_get_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _get_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_get_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _get_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_get_results_codec = _Codec(0, 1, _write_destination_get_results, _read_destination_get_results)
"""Wire codec for ``DestinationGetResults`` (0 data words, 1 pointers)."""


def _write_destination_put_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    if v.get("body") is not None:
        if v["body"] is not None:
            s.set_cap(1, caps.export_cap(v["body"]))
    if v.get("options") is not None:
        _write_options_codec.write(s.init_struct(2, 2, 4), v["options"], caps)


def _read_destination_put_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "key": s.get_text(0),
        "options": _write_options_codec.read(s.get_struct(2, 2, 4), caps),
    }
    body = caps.import_cap(s.get_cap_index(1))
    if not (body is None):
        out["body"] = body
    return out


_destination_put_params_codec = _Codec(0, 3, _write_destination_put_params, _read_destination_put_params)
"""Wire codec for ``DestinationPutParams`` (0 data words, 3 pointers)."""


def _write_destination_put_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _put_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_put_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _put_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_put_results_codec = _Codec(0, 1, _write_destination_put_results, _read_destination_put_results)
"""Wire codec for ``DestinationPutResults`` (0 data words, 1 pointers)."""


def _write_destination_copy_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["from"])
    s.set_text(1, v["to"])


def _read_destination_copy_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "from": s.get_text(0),
        "to": s.get_text(1),
    }


_destination_copy_params_codec = _Codec(0, 2, _write_destination_copy_params, _read_destination_copy_params)
"""Wire codec for ``DestinationCopyParams`` (0 data words, 2 pointers)."""


def _write_destination_copy_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _copy_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_copy_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _copy_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_copy_results_codec = _Codec(0, 1, _write_destination_copy_results, _read_destination_copy_results)
"""Wire codec for ``DestinationCopyResults`` (0 data words, 1 pointers)."""


def _write_destination_delete_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])


def _read_destination_delete_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
    }


_destination_delete_params_codec = _Codec(0, 1, _write_destination_delete_params, _read_destination_delete_params)
"""Wire codec for ``DestinationDeleteParams`` (0 data words, 1 pointers)."""


def _write_destination_delete_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_delete_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_delete_results_codec = _Codec(0, 1, _write_destination_delete_results, _read_destination_delete_results)
"""Wire codec for ``DestinationDeleteResults`` (0 data words, 1 pointers)."""


def _write_destination_commit_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_text(1, v["commitToken"])


def _read_destination_commit_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "commitToken": s.get_text(1),
    }


_destination_commit_params_codec = _Codec(0, 2, _write_destination_commit_params, _read_destination_commit_params)
"""Wire codec for ``DestinationCommitParams`` (0 data words, 2 pointers)."""


def _write_destination_commit_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _put_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_commit_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _put_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_commit_results_codec = _Codec(0, 1, _write_destination_commit_results, _read_destination_commit_results)
"""Wire codec for ``DestinationCommitResults`` (0 data words, 1 pointers)."""


def _write_destination_abort_stage_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_text(1, v["commitToken"])


def _read_destination_abort_stage_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "commitToken": s.get_text(1),
    }


_destination_abort_stage_params_codec = _Codec(0, 2, _write_destination_abort_stage_params, _read_destination_abort_stage_params)
"""Wire codec for ``DestinationAbortStageParams`` (0 data words, 2 pointers)."""


def _write_destination_abort_stage_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_abort_stage_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_abort_stage_results_codec = _Codec(0, 1, _write_destination_abort_stage_results, _read_destination_abort_stage_results)
"""Wire codec for ``DestinationAbortStageResults`` (0 data words, 1 pointers)."""


def _write_destination_move_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["from"])
    s.set_text(1, v["to"])
    if v.get("options") is not None:
        _move_options_codec.write(s.init_struct(2, 1, 1), v["options"], caps)


def _read_destination_move_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "from": s.get_text(0),
        "to": s.get_text(1),
        "options": _move_options_codec.read(s.get_struct(2, 1, 1), caps),
    }


_destination_move_params_codec = _Codec(0, 3, _write_destination_move_params, _read_destination_move_params)
"""Wire codec for ``DestinationMoveParams`` (0 data words, 3 pointers)."""


def _write_destination_move_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _move_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_move_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _move_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_move_results_codec = _Codec(0, 1, _write_destination_move_results, _read_destination_move_results)
"""Wire codec for ``DestinationMoveResults`` (0 data words, 1 pointers)."""


def _write_destination_move_many_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _move_many_request_codec.write(s.init_struct(0, 1, 3), v["request"], caps)


def _read_destination_move_many_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _move_many_request_codec.read(s.get_struct(0, 1, 3), caps),
    }


_destination_move_many_params_codec = _Codec(0, 1, _write_destination_move_many_params, _read_destination_move_many_params)
"""Wire codec for ``DestinationMoveManyParams`` (0 data words, 1 pointers)."""


def _write_destination_move_many_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _move_many_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_move_many_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _move_many_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_move_many_results_codec = _Codec(0, 1, _write_destination_move_many_results, _read_destination_move_many_results)
"""Wire codec for ``DestinationMoveManyResults`` (0 data words, 1 pointers)."""


def _write_destination_delete_many_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["keys"])


def _read_destination_delete_many_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "keys": s.get_text_list(0),
    }


_destination_delete_many_params_codec = _Codec(0, 1, _write_destination_delete_many_params, _read_destination_delete_many_params)
"""Wire codec for ``DestinationDeleteManyParams`` (0 data words, 1 pointers)."""


def _write_destination_delete_many_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _delete_many_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_delete_many_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _delete_many_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_delete_many_results_codec = _Codec(0, 1, _write_destination_delete_many_results, _read_destination_delete_many_results)
"""Wire codec for ``DestinationDeleteManyResults`` (0 data words, 1 pointers)."""


def _write_destination_head_many_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["keys"])


def _read_destination_head_many_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "keys": s.get_text_list(0),
    }


_destination_head_many_params_codec = _Codec(0, 1, _write_destination_head_many_params, _read_destination_head_many_params)
"""Wire codec for ``DestinationHeadManyParams`` (0 data words, 1 pointers)."""


def _write_destination_head_many_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _head_many_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_head_many_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _head_many_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_head_many_results_codec = _Codec(0, 1, _write_destination_head_many_results, _read_destination_head_many_results)
"""Wire codec for ``DestinationHeadManyResults`` (0 data words, 1 pointers)."""


def _write_destination_changes_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _changes_request_codec.write(s.init_struct(0, 1, 1), v["request"], caps)


def _read_destination_changes_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _changes_request_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_changes_params_codec = _Codec(0, 1, _write_destination_changes_params, _read_destination_changes_params)
"""Wire codec for ``DestinationChangesParams`` (0 data words, 1 pointers)."""


def _write_destination_changes_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _changes_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_changes_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _changes_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_changes_results_codec = _Codec(0, 1, _write_destination_changes_results, _read_destination_changes_results)
"""Wire codec for ``DestinationChangesResults`` (0 data words, 1 pointers)."""


def _write_destination_translate_keys_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["keys"])


def _read_destination_translate_keys_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "keys": s.get_text_list(0),
    }


_destination_translate_keys_params_codec = _Codec(0, 1, _write_destination_translate_keys_params, _read_destination_translate_keys_params)
"""Wire codec for ``DestinationTranslateKeysParams`` (0 data words, 1 pointers)."""


def _write_destination_translate_keys_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _translate_keys_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_translate_keys_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _translate_keys_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_translate_keys_results_codec = _Codec(0, 1, _write_destination_translate_keys_results, _read_destination_translate_keys_results)
"""Wire codec for ``DestinationTranslateKeysResults`` (0 data words, 1 pointers)."""


def _write_destination_delete_if_match_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_text(1, v["etag"])


def _read_destination_delete_if_match_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "etag": s.get_text(1),
    }


_destination_delete_if_match_params_codec = _Codec(0, 2, _write_destination_delete_if_match_params, _read_destination_delete_if_match_params)
"""Wire codec for ``DestinationDeleteIfMatchParams`` (0 data words, 2 pointers)."""


def _write_destination_delete_if_match_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_destination_delete_if_match_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_destination_delete_if_match_results_codec = _Codec(0, 1, _write_destination_delete_if_match_results, _read_destination_delete_if_match_results)
"""Wire codec for ``DestinationDeleteIfMatchResults`` (0 data words, 1 pointers)."""


def _write_source_open_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])


def _read_source_open_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
    }


_source_open_params_codec = _Codec(0, 1, _write_source_open_params, _read_source_open_params)
"""Wire codec for ``SourceOpenParams`` (0 data words, 1 pointers)."""


def _write_source_open_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _open_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_source_open_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _open_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_source_open_results_codec = _Codec(0, 1, _write_source_open_results, _read_source_open_results)
"""Wire codec for ``SourceOpenResults`` (0 data words, 1 pointers)."""


def _write_progress_sink_report_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_f32(0, v["percent"])
    s.set_text(0, v["message"])


def _read_progress_sink_report_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "percent": s.get_f32(0),
        "message": s.get_text(0),
    }


_progress_sink_report_params_codec = _Codec(1, 1, _write_progress_sink_report_params, _read_progress_sink_report_params)
"""Wire codec for ``ProgressSinkReportParams`` (1 data words, 1 pointers)."""


def _write_progress_sink_report_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_progress_sink_report_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_progress_sink_report_results_codec = _Codec(0, 1, _write_progress_sink_report_results, _read_progress_sink_report_results)
"""Wire codec for ``ProgressSinkReportResults`` (0 data words, 1 pointers)."""


def _write_cancellation_poll_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_cancellation_poll_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_cancellation_poll_params_codec = _Codec(0, 0, _write_cancellation_poll_params, _read_cancellation_poll_params)
"""Wire codec for ``CancellationPollParams`` (0 data words, 0 pointers)."""


def _write_cancellation_poll_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_bool(0, v["cancelled"])


def _read_cancellation_poll_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "cancelled": s.get_bool(0),
    }


_cancellation_poll_results_codec = _Codec(1, 0, _write_cancellation_poll_results, _read_cancellation_poll_results)
"""Wire codec for ``CancellationPollResults`` (1 data words, 0 pointers)."""


def _write_job_runner_job_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("controller") is not None:
        _job_controller_codec.write(s.init_struct(0, 0, 5), v["controller"], caps)


def _read_job_runner_job_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "controller": _job_controller_codec.read(s.get_struct(0, 0, 5), caps),
    }


_job_runner_job_params_codec = _Codec(0, 1, _write_job_runner_job_params, _read_job_runner_job_params)
"""Wire codec for ``JobRunnerJobParams`` (0 data words, 1 pointers)."""


def _write_job_runner_job_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _handle_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_job_runner_job_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _handle_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_job_runner_job_results_codec = _Codec(0, 1, _write_job_runner_job_results, _read_job_runner_job_results)
"""Wire codec for ``JobRunnerJobResults`` (0 data words, 1 pointers)."""


def _write_event_consumer_event_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("batch") is not None:
        _event_batch_codec.write(s.init_struct(0, 0, 1), v["batch"], caps)


def _read_event_consumer_event_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "batch": _event_batch_codec.read(s.get_struct(0, 0, 1), caps),
    }


_event_consumer_event_params_codec = _Codec(0, 1, _write_event_consumer_event_params, _read_event_consumer_event_params)
"""Wire codec for ``EventConsumerEventParams`` (0 data words, 1 pointers)."""


def _write_event_consumer_event_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _event_batch_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_event_consumer_event_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _event_batch_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_event_consumer_event_results_codec = _Codec(0, 1, _write_event_consumer_event_results, _read_event_consumer_event_results)
"""Wire codec for ``EventConsumerEventResults`` (0 data words, 1 pointers)."""


def _write_event_publisher_publish_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("event") is not None:
        _plugin_event_codec.write(s.init_struct(0, 2, 5), v["event"], caps)


def _read_event_publisher_publish_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "event": _plugin_event_codec.read(s.get_struct(0, 2, 5), caps),
    }


_event_publisher_publish_params_codec = _Codec(0, 1, _write_event_publisher_publish_params, _read_event_publisher_publish_params)
"""Wire codec for ``EventPublisherPublishParams`` (0 data words, 1 pointers)."""


def _write_event_publisher_publish_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _publish_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_event_publisher_publish_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _publish_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_event_publisher_publish_results_codec = _Codec(0, 1, _write_event_publisher_publish_results, _read_event_publisher_publish_results)
"""Wire codec for ``EventPublisherPublishResults`` (0 data words, 1 pointers)."""


def _write_event_publisher_read_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _event_read_request_codec.write(s.init_struct(0, 2, 2), v["request"], caps)


def _read_event_publisher_read_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _event_read_request_codec.read(s.get_struct(0, 2, 2), caps),
    }


_event_publisher_read_params_codec = _Codec(0, 1, _write_event_publisher_read_params, _read_event_publisher_read_params)
"""Wire codec for ``EventPublisherReadParams`` (0 data words, 1 pointers)."""


def _write_event_publisher_read_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _event_read_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_event_publisher_read_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _event_read_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_event_publisher_read_results_codec = _Codec(0, 1, _write_event_publisher_read_results, _read_event_publisher_read_results)
"""Wire codec for ``EventPublisherReadResults`` (0 data words, 1 pointers)."""


def _write_scheduled_handler_scheduled_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("controller") is not None:
        _scheduled_controller_codec.write(s.init_struct(0, 3, 2), v["controller"], caps)
    if v.get("cancel") is not None:
        if v["cancel"] is not None:
            s.set_cap(1, caps.export_cap(v["cancel"]))


def _read_scheduled_handler_scheduled_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "controller": _scheduled_controller_codec.read(s.get_struct(0, 3, 2), caps),
    }
    cancel = caps.import_cap(s.get_cap_index(1))
    if not (cancel is None):
        out["cancel"] = cancel
    return out


_scheduled_handler_scheduled_params_codec = _Codec(0, 2, _write_scheduled_handler_scheduled_params, _read_scheduled_handler_scheduled_params)
"""Wire codec for ``ScheduledHandlerScheduledParams`` (0 data words, 2 pointers)."""


def _write_scheduled_handler_scheduled_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_scheduled_handler_scheduled_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_scheduled_handler_scheduled_results_codec = _Codec(0, 1, _write_scheduled_handler_scheduled_results, _read_scheduled_handler_scheduled_results)
"""Wire codec for ``ScheduledHandlerScheduledResults`` (0 data words, 1 pointers)."""


def _write_queue_consumer_queue_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("batch") is not None:
        _queue_batch_codec.write(s.init_struct(0, 0, 2), v["batch"], caps)


def _read_queue_consumer_queue_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "batch": _queue_batch_codec.read(s.get_struct(0, 0, 2), caps),
    }


_queue_consumer_queue_params_codec = _Codec(0, 1, _write_queue_consumer_queue_params, _read_queue_consumer_queue_params)
"""Wire codec for ``QueueConsumerQueueParams`` (0 data words, 1 pointers)."""


def _write_queue_consumer_queue_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _queue_batch_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_queue_consumer_queue_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _queue_batch_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_queue_consumer_queue_results_codec = _Codec(0, 1, _write_queue_consumer_queue_results, _read_queue_consumer_queue_results)
"""Wire codec for ``QueueConsumerQueueResults`` (0 data words, 1 pointers)."""


def _write_queue_producer_send_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("message") is not None:
        _queue_send_message_codec.write(s.init_struct(0, 1, 2), v["message"], caps)


def _read_queue_producer_send_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "message": _queue_send_message_codec.read(s.get_struct(0, 1, 2), caps),
    }


_queue_producer_send_params_codec = _Codec(0, 1, _write_queue_producer_send_params, _read_queue_producer_send_params)
"""Wire codec for ``QueueProducerSendParams`` (0 data words, 1 pointers)."""


def _write_queue_producer_send_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _queue_send_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_queue_producer_send_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _queue_send_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_queue_producer_send_results_codec = _Codec(0, 1, _write_queue_producer_send_results, _read_queue_producer_send_results)
"""Wire codec for ``QueueProducerSendResults`` (0 data words, 1 pointers)."""


def _write_queue_producer_send_batch_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["messages"]), 1, 2)
    for item, elem in zip(items, v["messages"], strict=True):
        _queue_send_message_codec.write(item, elem, caps)
    s.set_u32(0, v["delaySeconds"])


def _read_queue_producer_send_batch_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "messages": [_queue_send_message_codec.read(item, caps) for item in s.get_struct_list(0, 1, 2)],
        "delaySeconds": s.get_u32(0),
    }


_queue_producer_send_batch_params_codec = _Codec(1, 1, _write_queue_producer_send_batch_params, _read_queue_producer_send_batch_params)
"""Wire codec for ``QueueProducerSendBatchParams`` (1 data words, 1 pointers)."""


def _write_queue_producer_send_batch_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _queue_send_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_queue_producer_send_batch_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _queue_send_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_queue_producer_send_batch_results_codec = _Codec(0, 1, _write_queue_producer_send_batch_results, _read_queue_producer_send_batch_results)
"""Wire codec for ``QueueProducerSendBatchResults`` (0 data words, 1 pointers)."""


def _write_kv_namespace_get_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])


def _read_kv_namespace_get_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
    }


_kv_namespace_get_params_codec = _Codec(0, 1, _write_kv_namespace_get_params, _read_kv_namespace_get_params)
"""Wire codec for ``KvNamespaceGetParams`` (0 data words, 1 pointers)."""


def _write_kv_namespace_get_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _kv_get_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_kv_namespace_get_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _kv_get_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_kv_namespace_get_results_codec = _Codec(0, 1, _write_kv_namespace_get_results, _read_kv_namespace_get_results)
"""Wire codec for ``KvNamespaceGetResults`` (0 data words, 1 pointers)."""


def _write_kv_namespace_put_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])
    s.set_data(1, v["value"])
    if v.get("options") is not None:
        _kv_put_options_codec.write(s.init_struct(2, 2, 1), v["options"], caps)


def _read_kv_namespace_put_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
        "value": s.get_data(1),
        "options": _kv_put_options_codec.read(s.get_struct(2, 2, 1), caps),
    }


_kv_namespace_put_params_codec = _Codec(0, 3, _write_kv_namespace_put_params, _read_kv_namespace_put_params)
"""Wire codec for ``KvNamespacePutParams`` (0 data words, 3 pointers)."""


def _write_kv_namespace_put_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _kv_put_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_kv_namespace_put_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _kv_put_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_kv_namespace_put_results_codec = _Codec(0, 1, _write_kv_namespace_put_results, _read_kv_namespace_put_results)
"""Wire codec for ``KvNamespacePutResults`` (0 data words, 1 pointers)."""


def _write_kv_namespace_delete_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["key"])


def _read_kv_namespace_delete_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "key": s.get_text(0),
    }


_kv_namespace_delete_params_codec = _Codec(0, 1, _write_kv_namespace_delete_params, _read_kv_namespace_delete_params)
"""Wire codec for ``KvNamespaceDeleteParams`` (0 data words, 1 pointers)."""


def _write_kv_namespace_delete_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _kv_delete_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_kv_namespace_delete_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _kv_delete_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_kv_namespace_delete_results_codec = _Codec(0, 1, _write_kv_namespace_delete_results, _read_kv_namespace_delete_results)
"""Wire codec for ``KvNamespaceDeleteResults`` (0 data words, 1 pointers)."""


def _write_kv_namespace_list_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("options") is not None:
        _kv_list_options_codec.write(s.init_struct(0, 1, 2), v["options"], caps)


def _read_kv_namespace_list_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "options": _kv_list_options_codec.read(s.get_struct(0, 1, 2), caps),
    }


_kv_namespace_list_params_codec = _Codec(0, 1, _write_kv_namespace_list_params, _read_kv_namespace_list_params)
"""Wire codec for ``KvNamespaceListParams`` (0 data words, 1 pointers)."""


def _write_kv_namespace_list_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _kv_list_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_kv_namespace_list_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _kv_list_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_kv_namespace_list_results_codec = _Codec(0, 1, _write_kv_namespace_list_results, _read_kv_namespace_list_results)
"""Wire codec for ``KvNamespaceListResults`` (0 data words, 1 pointers)."""


def _write_metrics_dataset_write_data_points_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["points"]), 0, 3)
    for item, elem in zip(items, v["points"], strict=True):
        _data_point_codec.write(item, elem, caps)


def _read_metrics_dataset_write_data_points_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "points": [_data_point_codec.read(item, caps) for item in s.get_struct_list(0, 0, 3)],
    }


_metrics_dataset_write_data_points_params_codec = _Codec(0, 1, _write_metrics_dataset_write_data_points_params, _read_metrics_dataset_write_data_points_params)
"""Wire codec for ``MetricsDatasetWriteDataPointsParams`` (0 data words, 1 pointers)."""


def _write_metrics_dataset_write_data_points_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _write_data_points_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_metrics_dataset_write_data_points_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _write_data_points_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_metrics_dataset_write_data_points_results_codec = _Codec(0, 1, _write_metrics_dataset_write_data_points_results, _read_metrics_dataset_write_data_points_results)
"""Wire codec for ``MetricsDatasetWriteDataPointsResults`` (0 data words, 1 pointers)."""


def _write_sockets_connect_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _socket_connect_request_codec.write(s.init_struct(0, 0, 7), v["request"], caps)


def _read_sockets_connect_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _socket_connect_request_codec.read(s.get_struct(0, 0, 7), caps),
    }


_sockets_connect_params_codec = _Codec(0, 1, _write_sockets_connect_params, _read_sockets_connect_params)
"""Wire codec for ``SocketsConnectParams`` (0 data words, 1 pointers)."""


def _write_sockets_connect_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _socket_connect_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_sockets_connect_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _socket_connect_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_sockets_connect_results_codec = _Codec(0, 1, _write_sockets_connect_results, _read_sockets_connect_results)
"""Wire codec for ``SocketsConnectResults`` (0 data words, 1 pointers)."""


def _write_sockets_send_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["socket"])
    if v.get("frame") is not None:
        _socket_frame_codec.write(s.init_struct(1, 1, 1), v["frame"], caps)


def _read_sockets_send_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "socket": s.get_text(0),
        "frame": _socket_frame_codec.read(s.get_struct(1, 1, 1), caps),
    }


_sockets_send_params_codec = _Codec(0, 2, _write_sockets_send_params, _read_sockets_send_params)
"""Wire codec for ``SocketsSendParams`` (0 data words, 2 pointers)."""


def _write_sockets_send_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_sockets_send_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_sockets_send_results_codec = _Codec(0, 1, _write_sockets_send_results, _read_sockets_send_results)
"""Wire codec for ``SocketsSendResults`` (0 data words, 1 pointers)."""


def _write_sockets_close_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["socket"])
    s.set_u16(0, v["code"])
    s.set_text(1, v["reason"])


def _read_sockets_close_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "socket": s.get_text(0),
        "code": s.get_u16(0),
        "reason": s.get_text(1),
    }


_sockets_close_params_codec = _Codec(1, 2, _write_sockets_close_params, _read_sockets_close_params)
"""Wire codec for ``SocketsCloseParams`` (1 data words, 2 pointers)."""


def _write_sockets_close_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_sockets_close_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_sockets_close_results_codec = _Codec(0, 1, _write_sockets_close_results, _read_sockets_close_results)
"""Wire codec for ``SocketsCloseResults`` (0 data words, 1 pointers)."""


def _write_sockets_set_attachment_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["socket"])
    s.set_data(1, v["attachment"])


def _read_sockets_set_attachment_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "socket": s.get_text(0),
        "attachment": s.get_data(1),
    }


_sockets_set_attachment_params_codec = _Codec(0, 2, _write_sockets_set_attachment_params, _read_sockets_set_attachment_params)
"""Wire codec for ``SocketsSetAttachmentParams`` (0 data words, 2 pointers)."""


def _write_sockets_set_attachment_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_sockets_set_attachment_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_sockets_set_attachment_results_codec = _Codec(0, 1, _write_sockets_set_attachment_results, _read_sockets_set_attachment_results)
"""Wire codec for ``SocketsSetAttachmentResults`` (0 data words, 1 pointers)."""


def _write_sockets_list_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_sockets_list_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_sockets_list_params_codec = _Codec(0, 0, _write_sockets_list_params, _read_sockets_list_params)
"""Wire codec for ``SocketsListParams`` (0 data words, 0 pointers)."""


def _write_sockets_list_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _socket_list_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_sockets_list_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _socket_list_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_sockets_list_results_codec = _Codec(0, 1, _write_sockets_list_results, _read_sockets_list_results)
"""Wire codec for ``SocketsListResults`` (0 data words, 1 pointers)."""


def _write_sockets_set_heartbeat_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["socket"])
    if v.get("heartbeat") is not None:
        _socket_heartbeat_codec.write(s.init_struct(1, 1, 3), v["heartbeat"], caps)


def _read_sockets_set_heartbeat_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "socket": s.get_text(0),
        "heartbeat": _socket_heartbeat_codec.read(s.get_struct(1, 1, 3), caps),
    }


_sockets_set_heartbeat_params_codec = _Codec(0, 2, _write_sockets_set_heartbeat_params, _read_sockets_set_heartbeat_params)
"""Wire codec for ``SocketsSetHeartbeatParams`` (0 data words, 2 pointers)."""


def _write_sockets_set_heartbeat_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_sockets_set_heartbeat_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_sockets_set_heartbeat_results_codec = _Codec(0, 1, _write_sockets_set_heartbeat_results, _read_sockets_set_heartbeat_results)
"""Wire codec for ``SocketsSetHeartbeatResults`` (0 data words, 1 pointers)."""


def _write_socket_handler_message_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("event") is not None:
        _socket_message_codec.write(s.init_struct(0, 0, 3), v["event"], caps)


def _read_socket_handler_message_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "event": _socket_message_codec.read(s.get_struct(0, 0, 3), caps),
    }


_socket_handler_message_params_codec = _Codec(0, 1, _write_socket_handler_message_params, _read_socket_handler_message_params)
"""Wire codec for ``SocketHandlerMessageParams`` (0 data words, 1 pointers)."""


def _write_socket_handler_message_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _socket_message_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_socket_handler_message_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _socket_message_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_socket_handler_message_results_codec = _Codec(0, 1, _write_socket_handler_message_results, _read_socket_handler_message_results)
"""Wire codec for ``SocketHandlerMessageResults`` (0 data words, 1 pointers)."""


def _write_socket_handler_closed_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("event") is not None:
        _socket_closed_codec.write(s.init_struct(0, 1, 3), v["event"], caps)


def _read_socket_handler_closed_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "event": _socket_closed_codec.read(s.get_struct(0, 1, 3), caps),
    }


_socket_handler_closed_params_codec = _Codec(0, 1, _write_socket_handler_closed_params, _read_socket_handler_closed_params)
"""Wire codec for ``SocketHandlerClosedParams`` (0 data words, 1 pointers)."""


def _write_socket_handler_closed_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_socket_handler_closed_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_socket_handler_closed_results_codec = _Codec(0, 1, _write_socket_handler_closed_results, _read_socket_handler_closed_results)
"""Wire codec for ``SocketHandlerClosedResults`` (0 data words, 1 pointers)."""


def _write_origin_fetch_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _origin_request_codec.write(s.init_struct(0, 0, 4), v["request"], caps)
    if v.get("body") is not None:
        if v["body"] is not None:
            s.set_cap(1, caps.export_cap(v["body"]))


def _read_origin_fetch_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "request": _origin_request_codec.read(s.get_struct(0, 0, 4), caps),
    }
    body = caps.import_cap(s.get_cap_index(1))
    if not (body is None):
        out["body"] = body
    return out


_origin_fetch_params_codec = _Codec(0, 2, _write_origin_fetch_params, _read_origin_fetch_params)
"""Wire codec for ``OriginFetchParams`` (0 data words, 2 pointers)."""


def _write_origin_fetch_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _origin_fetch_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_origin_fetch_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _origin_fetch_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_origin_fetch_results_codec = _Codec(0, 1, _write_origin_fetch_results, _read_origin_fetch_results)
"""Wire codec for ``OriginFetchResults`` (0 data words, 1 pointers)."""


def _write_origin_connect_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _origin_request_codec.write(s.init_struct(0, 0, 4), v["request"], caps)
    s.set_data(1, v["attachment"])


def _read_origin_connect_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _origin_request_codec.read(s.get_struct(0, 0, 4), caps),
        "attachment": s.get_data(1),
    }


_origin_connect_params_codec = _Codec(0, 2, _write_origin_connect_params, _read_origin_connect_params)
"""Wire codec for ``OriginConnectParams`` (0 data words, 2 pointers)."""


def _write_origin_connect_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _origin_connect_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_origin_connect_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _origin_connect_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_origin_connect_results_codec = _Codec(0, 1, _write_origin_connect_results, _read_origin_connect_results)
"""Wire codec for ``OriginConnectResults`` (0 data words, 1 pointers)."""


def _write_ingress_start_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_ingress_start_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_ingress_start_params_codec = _Codec(0, 0, _write_ingress_start_params, _read_ingress_start_params)
"""Wire codec for ``IngressStartParams`` (0 data words, 0 pointers)."""


def _write_ingress_start_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _ingress_start_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_ingress_start_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _ingress_start_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_ingress_start_results_codec = _Codec(0, 1, _write_ingress_start_results, _read_ingress_start_results)
"""Wire codec for ``IngressStartResults`` (0 data words, 1 pointers)."""


def _write_ingress_health_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_ingress_health_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_ingress_health_params_codec = _Codec(0, 0, _write_ingress_health_params, _read_ingress_health_params)
"""Wire codec for ``IngressHealthParams`` (0 data words, 0 pointers)."""


def _write_ingress_health_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _ingress_health_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_ingress_health_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _ingress_health_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_ingress_health_results_codec = _Codec(0, 1, _write_ingress_health_results, _read_ingress_health_results)
"""Wire codec for ``IngressHealthResults`` (0 data words, 1 pointers)."""


def _write_ingress_stop_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_ingress_stop_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_ingress_stop_params_codec = _Codec(0, 0, _write_ingress_stop_params, _read_ingress_stop_params)
"""Wire codec for ``IngressStopParams`` (0 data words, 0 pointers)."""


def _write_ingress_stop_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_ingress_stop_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_ingress_stop_results_codec = _Codec(0, 1, _write_ingress_stop_results, _read_ingress_stop_results)
"""Wire codec for ``IngressStopResults`` (0 data words, 1 pointers)."""


def _write_provisioning_provision_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _provision_request_codec.write(s.init_struct(0, 0, 2), v["request"], caps)


def _read_provisioning_provision_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _provision_request_codec.read(s.get_struct(0, 0, 2), caps),
    }


_provisioning_provision_params_codec = _Codec(0, 1, _write_provisioning_provision_params, _read_provisioning_provision_params)
"""Wire codec for ``ProvisioningProvisionParams`` (0 data words, 1 pointers)."""


def _write_provisioning_provision_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _provision_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_provisioning_provision_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _provision_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_provisioning_provision_results_codec = _Codec(0, 1, _write_provisioning_provision_results, _read_provisioning_provision_results)
"""Wire codec for ``ProvisioningProvisionResults`` (0 data words, 1 pointers)."""


def _write_provisioning_deprovision_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _deprovision_request_codec.write(s.init_struct(0, 0, 1), v["request"], caps)


def _read_provisioning_deprovision_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _deprovision_request_codec.read(s.get_struct(0, 0, 1), caps),
    }


_provisioning_deprovision_params_codec = _Codec(0, 1, _write_provisioning_deprovision_params, _read_provisioning_deprovision_params)
"""Wire codec for ``ProvisioningDeprovisionParams`` (0 data words, 1 pointers)."""


def _write_provisioning_deprovision_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_provisioning_deprovision_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_provisioning_deprovision_results_codec = _Codec(0, 1, _write_provisioning_deprovision_results, _read_provisioning_deprovision_results)
"""Wire codec for ``ProvisioningDeprovisionResults`` (0 data words, 1 pointers)."""


def _write_observability_destination_health_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_observability_destination_health_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_observability_destination_health_params_codec = _Codec(0, 0, _write_observability_destination_health_params, _read_observability_destination_health_params)
"""Wire codec for ``ObservabilityDestinationHealthParams`` (0 data words, 0 pointers)."""


def _write_observability_destination_health_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _health_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_observability_destination_health_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _health_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_observability_destination_health_results_codec = _Codec(0, 1, _write_observability_destination_health_results, _read_observability_destination_health_results)
"""Wire codec for ``ObservabilityDestinationHealthResults`` (0 data words, 1 pointers)."""


def _write_observability_destination_logs_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("batch") is not None:
        _observability_batch_codec.write(s.init_struct(0, 5, 1), v["batch"], caps)


def _read_observability_destination_logs_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "batch": _observability_batch_codec.read(s.get_struct(0, 5, 1), caps),
    }


_observability_destination_logs_params_codec = _Codec(0, 1, _write_observability_destination_logs_params, _read_observability_destination_logs_params)
"""Wire codec for ``ObservabilityDestinationLogsParams`` (0 data words, 1 pointers)."""


def _write_observability_destination_logs_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _observability_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_observability_destination_logs_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _observability_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_observability_destination_logs_results_codec = _Codec(0, 1, _write_observability_destination_logs_results, _read_observability_destination_logs_results)
"""Wire codec for ``ObservabilityDestinationLogsResults`` (0 data words, 1 pointers)."""


def _write_observability_destination_traces_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("batch") is not None:
        _observability_batch_codec.write(s.init_struct(0, 5, 1), v["batch"], caps)


def _read_observability_destination_traces_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "batch": _observability_batch_codec.read(s.get_struct(0, 5, 1), caps),
    }


_observability_destination_traces_params_codec = _Codec(0, 1, _write_observability_destination_traces_params, _read_observability_destination_traces_params)
"""Wire codec for ``ObservabilityDestinationTracesParams`` (0 data words, 1 pointers)."""


def _write_observability_destination_traces_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _observability_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_observability_destination_traces_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _observability_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_observability_destination_traces_results_codec = _Codec(0, 1, _write_observability_destination_traces_results, _read_observability_destination_traces_results)
"""Wire codec for ``ObservabilityDestinationTracesResults`` (0 data words, 1 pointers)."""


def _write_observability_destination_metrics_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("batch") is not None:
        _observability_batch_codec.write(s.init_struct(0, 5, 1), v["batch"], caps)


def _read_observability_destination_metrics_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "batch": _observability_batch_codec.read(s.get_struct(0, 5, 1), caps),
    }


_observability_destination_metrics_params_codec = _Codec(0, 1, _write_observability_destination_metrics_params, _read_observability_destination_metrics_params)
"""Wire codec for ``ObservabilityDestinationMetricsParams`` (0 data words, 1 pointers)."""


def _write_observability_destination_metrics_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _observability_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_observability_destination_metrics_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _observability_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_observability_destination_metrics_results_codec = _Codec(0, 1, _write_observability_destination_metrics_results, _read_observability_destination_metrics_results)
"""Wire codec for ``ObservabilityDestinationMetricsResults`` (0 data words, 1 pointers)."""


def _write_observability_destination_query_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _observability_query_codec.write(s.init_struct(0, 3, 4), v["request"], caps)


def _read_observability_destination_query_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _observability_query_codec.read(s.get_struct(0, 3, 4), caps),
    }


_observability_destination_query_params_codec = _Codec(0, 1, _write_observability_destination_query_params, _read_observability_destination_query_params)
"""Wire codec for ``ObservabilityDestinationQueryParams`` (0 data words, 1 pointers)."""


def _write_observability_destination_query_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _observability_query_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_observability_destination_query_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _observability_query_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_observability_destination_query_results_codec = _Codec(0, 1, _write_observability_destination_query_results, _read_observability_destination_query_results)
"""Wire codec for ``ObservabilityDestinationQueryResults`` (0 data words, 1 pointers)."""


def _write_observability_destination_hot_rows_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _observability_hot_request_codec.write(s.init_struct(0, 3, 1), v["request"], caps)


def _read_observability_destination_hot_rows_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _observability_hot_request_codec.read(s.get_struct(0, 3, 1), caps),
    }


_observability_destination_hot_rows_params_codec = _Codec(0, 1, _write_observability_destination_hot_rows_params, _read_observability_destination_hot_rows_params)
"""Wire codec for ``ObservabilityDestinationHotRowsParams`` (0 data words, 1 pointers)."""


def _write_observability_destination_hot_rows_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _observability_hot_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_observability_destination_hot_rows_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _observability_hot_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_observability_destination_hot_rows_results_codec = _Codec(0, 1, _write_observability_destination_hot_rows_results, _read_observability_destination_hot_rows_results)
"""Wire codec for ``ObservabilityDestinationHotRowsResults`` (0 data words, 1 pointers)."""


def _write_observability_destination_data_points_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("batch") is not None:
        _observability_batch_codec.write(s.init_struct(0, 5, 1), v["batch"], caps)


def _read_observability_destination_data_points_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "batch": _observability_batch_codec.read(s.get_struct(0, 5, 1), caps),
    }


_observability_destination_data_points_params_codec = _Codec(0, 1, _write_observability_destination_data_points_params, _read_observability_destination_data_points_params)
"""Wire codec for ``ObservabilityDestinationDataPointsParams`` (0 data words, 1 pointers)."""


def _write_observability_destination_data_points_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _observability_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_observability_destination_data_points_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _observability_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_observability_destination_data_points_results_codec = _Codec(0, 1, _write_observability_destination_data_points_results, _read_observability_destination_data_points_results)
"""Wire codec for ``ObservabilityDestinationDataPointsResults`` (0 data words, 1 pointers)."""


def _write_observability_destination_tail_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("batch") is not None:
        _observability_batch_codec.write(s.init_struct(0, 5, 1), v["batch"], caps)


def _read_observability_destination_tail_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "batch": _observability_batch_codec.read(s.get_struct(0, 5, 1), caps),
    }


_observability_destination_tail_params_codec = _Codec(0, 1, _write_observability_destination_tail_params, _read_observability_destination_tail_params)
"""Wire codec for ``ObservabilityDestinationTailParams`` (0 data words, 1 pointers)."""


def _write_observability_destination_tail_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _observability_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_observability_destination_tail_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _observability_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_observability_destination_tail_results_codec = _Codec(0, 1, _write_observability_destination_tail_results, _read_observability_destination_tail_results)
"""Wire codec for ``ObservabilityDestinationTailResults`` (0 data words, 1 pointers)."""


def _write_webhooks_url_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["name"])


def _read_webhooks_url_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "name": s.get_text(0),
    }


_webhooks_url_params_codec = _Codec(0, 1, _write_webhooks_url_params, _read_webhooks_url_params)
"""Wire codec for ``WebhooksUrlParams`` (0 data words, 1 pointers)."""


def _write_webhooks_url_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _webhook_url_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_webhooks_url_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _webhook_url_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_webhooks_url_results_codec = _Codec(0, 1, _write_webhooks_url_results, _read_webhooks_url_results)
"""Wire codec for ``WebhooksUrlResults`` (0 data words, 1 pointers)."""


def _write_webhooks_pull_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _webhook_pull_request_codec.write(s.init_struct(0, 1, 1), v["request"], caps)


def _read_webhooks_pull_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _webhook_pull_request_codec.read(s.get_struct(0, 1, 1), caps),
    }


_webhooks_pull_params_codec = _Codec(0, 1, _write_webhooks_pull_params, _read_webhooks_pull_params)
"""Wire codec for ``WebhooksPullParams`` (0 data words, 1 pointers)."""


def _write_webhooks_pull_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _webhook_pull_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_webhooks_pull_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _webhook_pull_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_webhooks_pull_results_codec = _Codec(0, 1, _write_webhooks_pull_results, _read_webhooks_pull_results)
"""Wire codec for ``WebhooksPullResults`` (0 data words, 1 pointers)."""


def _write_webhooks_ack_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _webhook_ack_request_codec.write(s.init_struct(0, 0, 3), v["request"], caps)


def _read_webhooks_ack_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _webhook_ack_request_codec.read(s.get_struct(0, 0, 3), caps),
    }


_webhooks_ack_params_codec = _Codec(0, 1, _write_webhooks_ack_params, _read_webhooks_ack_params)
"""Wire codec for ``WebhooksAckParams`` (0 data words, 1 pointers)."""


def _write_webhooks_ack_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_webhooks_ack_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_webhooks_ack_results_codec = _Codec(0, 1, _write_webhooks_ack_results, _read_webhooks_ack_results)
"""Wire codec for ``WebhooksAckResults`` (0 data words, 1 pointers)."""


def _write_webhook_handler_delivered_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("event") is not None:
        _webhook_delivered_codec.write(s.init_struct(0, 1, 1), v["event"], caps)


def _read_webhook_handler_delivered_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "event": _webhook_delivered_codec.read(s.get_struct(0, 1, 1), caps),
    }


_webhook_handler_delivered_params_codec = _Codec(0, 1, _write_webhook_handler_delivered_params, _read_webhook_handler_delivered_params)
"""Wire codec for ``WebhookHandlerDeliveredParams`` (0 data words, 1 pointers)."""


def _write_webhook_handler_delivered_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_webhook_handler_delivered_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_webhook_handler_delivered_results_codec = _Codec(0, 1, _write_webhook_handler_delivered_results, _read_webhook_handler_delivered_results)
"""Wire codec for ``WebhookHandlerDeliveredResults`` (0 data words, 1 pointers)."""


def _write_webhook_handler_respond_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _webhook_request_codec.write(s.init_struct(0, 2, 3), v["request"], caps)


def _read_webhook_handler_respond_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _webhook_request_codec.read(s.get_struct(0, 2, 3), caps),
    }


_webhook_handler_respond_params_codec = _Codec(0, 1, _write_webhook_handler_respond_params, _read_webhook_handler_respond_params)
"""Wire codec for ``WebhookHandlerRespondParams`` (0 data words, 1 pointers)."""


def _write_webhook_handler_respond_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _webhook_respond_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_webhook_handler_respond_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _webhook_respond_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_webhook_handler_respond_results_codec = _Codec(0, 1, _write_webhook_handler_respond_results, _read_webhook_handler_respond_results)
"""Wire codec for ``WebhookHandlerRespondResults`` (0 data words, 1 pointers)."""


def _write_content_source_login_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _login_params_codec.write(s.init_struct(0, 2, 11), v["params"], caps)


def _read_content_source_login_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _login_params_codec.read(s.get_struct(0, 2, 11), caps),
    }


_content_source_login_params_codec = _Codec(0, 1, _write_content_source_login_params, _read_content_source_login_params)
"""Wire codec for ``ContentSourceLoginParams`` (0 data words, 1 pointers)."""


def _write_content_source_login_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _login_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_login_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _login_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_login_results_codec = _Codec(0, 1, _write_content_source_login_results, _read_content_source_login_results)
"""Wire codec for ``ContentSourceLoginResults`` (0 data words, 1 pointers)."""


def _write_content_source_scan_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _scan_params_codec.write(s.init_struct(0, 1, 5), v["params"], caps)


def _read_content_source_scan_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _scan_params_codec.read(s.get_struct(0, 1, 5), caps),
    }


_content_source_scan_params_codec = _Codec(0, 1, _write_content_source_scan_params, _read_content_source_scan_params)
"""Wire codec for ``ContentSourceScanParams`` (0 data words, 1 pointers)."""


def _write_content_source_scan_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _scan_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_scan_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _scan_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_scan_results_codec = _Codec(0, 1, _write_content_source_scan_results, _read_content_source_scan_results)
"""Wire codec for ``ContentSourceScanResults`` (0 data words, 1 pointers)."""


def _write_content_source_fetch_title_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _fetch_title_params_codec.write(s.init_struct(0, 1, 8), v["params"], caps)


def _read_content_source_fetch_title_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _fetch_title_params_codec.read(s.get_struct(0, 1, 8), caps),
    }


_content_source_fetch_title_params_codec = _Codec(0, 1, _write_content_source_fetch_title_params, _read_content_source_fetch_title_params)
"""Wire codec for ``ContentSourceFetchTitleParams`` (0 data words, 1 pointers)."""


def _write_content_source_fetch_title_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _fetch_title_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_fetch_title_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _fetch_title_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_fetch_title_results_codec = _Codec(0, 1, _write_content_source_fetch_title_results, _read_content_source_fetch_title_results)
"""Wire codec for ``ContentSourceFetchTitleResults`` (0 data words, 1 pointers)."""


def _write_content_source_list_accounts_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_content_source_list_accounts_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_content_source_list_accounts_params_codec = _Codec(0, 0, _write_content_source_list_accounts_params, _read_content_source_list_accounts_params)
"""Wire codec for ``ContentSourceListAccountsParams`` (0 data words, 0 pointers)."""


def _write_content_source_list_accounts_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _source_accounts_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_list_accounts_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _source_accounts_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_list_accounts_results_codec = _Codec(0, 1, _write_content_source_list_accounts_results, _read_content_source_list_accounts_results)
"""Wire codec for ``ContentSourceListAccountsResults`` (0 data words, 1 pointers)."""


def _write_content_source_login_start_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _login_params_codec.write(s.init_struct(0, 2, 11), v["params"], caps)


def _read_content_source_login_start_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _login_params_codec.read(s.get_struct(0, 2, 11), caps),
    }


_content_source_login_start_params_codec = _Codec(0, 1, _write_content_source_login_start_params, _read_content_source_login_start_params)
"""Wire codec for ``ContentSourceLoginStartParams`` (0 data words, 1 pointers)."""


def _write_content_source_login_start_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _login_start_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_login_start_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _login_start_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_login_start_results_codec = _Codec(0, 1, _write_content_source_login_start_results, _read_content_source_login_start_results)
"""Wire codec for ``ContentSourceLoginStartResults`` (0 data words, 1 pointers)."""


def _write_content_source_login_complete_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _login_complete_params_codec.write(s.init_struct(0, 0, 1), v["params"], caps)


def _read_content_source_login_complete_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _login_complete_params_codec.read(s.get_struct(0, 0, 1), caps),
    }


_content_source_login_complete_params_codec = _Codec(0, 1, _write_content_source_login_complete_params, _read_content_source_login_complete_params)
"""Wire codec for ``ContentSourceLoginCompleteParams`` (0 data words, 1 pointers)."""


def _write_content_source_login_complete_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _login_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_login_complete_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _login_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_login_complete_results_codec = _Codec(0, 1, _write_content_source_login_complete_results, _read_content_source_login_complete_results)
"""Wire codec for ``ContentSourceLoginCompleteResults`` (0 data words, 1 pointers)."""


def _write_content_source_search_catalog_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _search_catalog_params_codec.write(s.init_struct(0, 2, 3), v["params"], caps)


def _read_content_source_search_catalog_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _search_catalog_params_codec.read(s.get_struct(0, 2, 3), caps),
    }


_content_source_search_catalog_params_codec = _Codec(0, 1, _write_content_source_search_catalog_params, _read_content_source_search_catalog_params)
"""Wire codec for ``ContentSourceSearchCatalogParams`` (0 data words, 1 pointers)."""


def _write_content_source_search_catalog_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _catalog_hits_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_search_catalog_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _catalog_hits_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_search_catalog_results_codec = _Codec(0, 1, _write_content_source_search_catalog_results, _read_content_source_search_catalog_results)
"""Wire codec for ``ContentSourceSearchCatalogResults`` (0 data words, 1 pointers)."""


def _write_content_source_expand_candidates_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _expand_candidates_params_codec.write(s.init_struct(0, 1, 10), v["params"], caps)


def _read_content_source_expand_candidates_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _expand_candidates_params_codec.read(s.get_struct(0, 1, 10), caps),
    }


_content_source_expand_candidates_params_codec = _Codec(0, 1, _write_content_source_expand_candidates_params, _read_content_source_expand_candidates_params)
"""Wire codec for ``ContentSourceExpandCandidatesParams`` (0 data words, 1 pointers)."""


def _write_content_source_expand_candidates_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _catalog_hits_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_expand_candidates_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _catalog_hits_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_expand_candidates_results_codec = _Codec(0, 1, _write_content_source_expand_candidates_results, _read_content_source_expand_candidates_results)
"""Wire codec for ``ContentSourceExpandCandidatesResults`` (0 data words, 1 pointers)."""


def _write_content_source_purchase_hint_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _purchase_hint_params_codec.write(s.init_struct(0, 1, 6), v["params"], caps)


def _read_content_source_purchase_hint_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _purchase_hint_params_codec.read(s.get_struct(0, 1, 6), caps),
    }


_content_source_purchase_hint_params_codec = _Codec(0, 1, _write_content_source_purchase_hint_params, _read_content_source_purchase_hint_params)
"""Wire codec for ``ContentSourcePurchaseHintParams`` (0 data words, 1 pointers)."""


def _write_content_source_purchase_hint_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _purchase_hint_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_purchase_hint_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _purchase_hint_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_purchase_hint_results_codec = _Codec(0, 1, _write_content_source_purchase_hint_results, _read_content_source_purchase_hint_results)
"""Wire codec for ``ContentSourcePurchaseHintResults`` (0 data words, 1 pointers)."""


def _write_content_source_list_deals_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _list_deals_params_codec.write(s.init_struct(0, 1, 0), v["params"], caps)


def _read_content_source_list_deals_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _list_deals_params_codec.read(s.get_struct(0, 1, 0), caps),
    }


_content_source_list_deals_params_codec = _Codec(0, 1, _write_content_source_list_deals_params, _read_content_source_list_deals_params)
"""Wire codec for ``ContentSourceListDealsParams`` (0 data words, 1 pointers)."""


def _write_content_source_list_deals_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _catalog_hits_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_list_deals_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _catalog_hits_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_list_deals_results_codec = _Codec(0, 1, _write_content_source_list_deals_results, _read_content_source_list_deals_results)
"""Wire codec for ``ContentSourceListDealsResults`` (0 data words, 1 pointers)."""


def _write_content_source_health_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_content_source_health_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_content_source_health_params_codec = _Codec(0, 0, _write_content_source_health_params, _read_content_source_health_params)
"""Wire codec for ``ContentSourceHealthParams`` (0 data words, 0 pointers)."""


def _write_content_source_health_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _health_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_health_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _health_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_health_results_codec = _Codec(0, 1, _write_content_source_health_results, _read_content_source_health_results)
"""Wire codec for ``ContentSourceHealthResults`` (0 data words, 1 pointers)."""


def _write_content_source_diagnose_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_content_source_diagnose_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_content_source_diagnose_params_codec = _Codec(0, 0, _write_content_source_diagnose_params, _read_content_source_diagnose_params)
"""Wire codec for ``ContentSourceDiagnoseParams`` (0 data words, 0 pointers)."""


def _write_content_source_diagnose_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _diagnose_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_diagnose_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _diagnose_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_diagnose_results_codec = _Codec(0, 1, _write_content_source_diagnose_results, _read_content_source_diagnose_results)
"""Wire codec for ``ContentSourceDiagnoseResults`` (0 data words, 1 pointers)."""


def _write_content_source_catalog_detail_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _catalog_detail_params_codec.write(s.init_struct(0, 0, 2), v["params"], caps)


def _read_content_source_catalog_detail_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _catalog_detail_params_codec.read(s.get_struct(0, 0, 2), caps),
    }


_content_source_catalog_detail_params_codec = _Codec(0, 1, _write_content_source_catalog_detail_params, _read_content_source_catalog_detail_params)
"""Wire codec for ``ContentSourceCatalogDetailParams`` (0 data words, 1 pointers)."""


def _write_content_source_catalog_detail_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _catalog_detail_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_catalog_detail_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _catalog_detail_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_catalog_detail_results_codec = _Codec(0, 1, _write_content_source_catalog_detail_results, _read_content_source_catalog_detail_results)
"""Wire codec for ``ContentSourceCatalogDetailResults`` (0 data words, 1 pointers)."""


def _write_content_source_revoke_account_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _revoke_account_params_codec.write(s.init_struct(0, 0, 2), v["params"], caps)


def _read_content_source_revoke_account_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _revoke_account_params_codec.read(s.get_struct(0, 0, 2), caps),
    }


_content_source_revoke_account_params_codec = _Codec(0, 1, _write_content_source_revoke_account_params, _read_content_source_revoke_account_params)
"""Wire codec for ``ContentSourceRevokeAccountParams`` (0 data words, 1 pointers)."""


def _write_content_source_revoke_account_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_revoke_account_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_revoke_account_results_codec = _Codec(0, 1, _write_content_source_revoke_account_results, _read_content_source_revoke_account_results)
"""Wire codec for ``ContentSourceRevokeAccountResults`` (0 data words, 1 pointers)."""


def _write_content_source_purchase_hints_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _purchase_hints_params_codec.write(s.init_struct(0, 0, 1), v["params"], caps)


def _read_content_source_purchase_hints_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _purchase_hints_params_codec.read(s.get_struct(0, 0, 1), caps),
    }


_content_source_purchase_hints_params_codec = _Codec(0, 1, _write_content_source_purchase_hints_params, _read_content_source_purchase_hints_params)
"""Wire codec for ``ContentSourcePurchaseHintsParams`` (0 data words, 1 pointers)."""


def _write_content_source_purchase_hints_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _purchase_hints_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_purchase_hints_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _purchase_hints_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_purchase_hints_results_codec = _Codec(0, 1, _write_content_source_purchase_hints_results, _read_content_source_purchase_hints_results)
"""Wire codec for ``ContentSourcePurchaseHintsResults`` (0 data words, 1 pointers)."""


def _write_content_source_quality_offers_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _quality_offers_params_codec.write(s.init_struct(0, 1, 5), v["params"], caps)


def _read_content_source_quality_offers_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _quality_offers_params_codec.read(s.get_struct(0, 1, 5), caps),
    }


_content_source_quality_offers_params_codec = _Codec(0, 1, _write_content_source_quality_offers_params, _read_content_source_quality_offers_params)
"""Wire codec for ``ContentSourceQualityOffersParams`` (0 data words, 1 pointers)."""


def _write_content_source_quality_offers_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _quality_offers_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_quality_offers_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _quality_offers_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_quality_offers_results_codec = _Codec(0, 1, _write_content_source_quality_offers_results, _read_content_source_quality_offers_results)
"""Wire codec for ``ContentSourceQualityOffersResults`` (0 data words, 1 pointers)."""


def _write_content_source_refresh_credentials_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _refresh_credentials_params_codec.write(s.init_struct(0, 1, 3), v["params"], caps)


def _read_content_source_refresh_credentials_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _refresh_credentials_params_codec.read(s.get_struct(0, 1, 3), caps),
    }


_content_source_refresh_credentials_params_codec = _Codec(0, 1, _write_content_source_refresh_credentials_params, _read_content_source_refresh_credentials_params)
"""Wire codec for ``ContentSourceRefreshCredentialsParams`` (0 data words, 1 pointers)."""


def _write_content_source_refresh_credentials_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _refresh_credentials_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_refresh_credentials_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _refresh_credentials_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_refresh_credentials_results_codec = _Codec(0, 1, _write_content_source_refresh_credentials_results, _read_content_source_refresh_credentials_results)
"""Wire codec for ``ContentSourceRefreshCredentialsResults`` (0 data words, 1 pointers)."""


def _write_content_source_login_request_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _sign_in_request_codec.write(s.init_struct(0, 0, 5), v["params"], caps)


def _read_content_source_login_request_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _sign_in_request_codec.read(s.get_struct(0, 0, 5), caps),
    }


_content_source_login_request_params_codec = _Codec(0, 1, _write_content_source_login_request_params, _read_content_source_login_request_params)
"""Wire codec for ``ContentSourceLoginRequestParams`` (0 data words, 1 pointers)."""


def _write_content_source_login_request_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _sign_in_response_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_login_request_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _sign_in_response_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_login_request_results_codec = _Codec(0, 1, _write_content_source_login_request_results, _read_content_source_login_request_results)
"""Wire codec for ``ContentSourceLoginRequestResults`` (0 data words, 1 pointers)."""


def _write_content_source_list_series_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _list_series_params_codec.write(s.init_struct(0, 1, 3), v["params"], caps)


def _read_content_source_list_series_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _list_series_params_codec.read(s.get_struct(0, 1, 3), caps),
    }


_content_source_list_series_params_codec = _Codec(0, 1, _write_content_source_list_series_params, _read_content_source_list_series_params)
"""Wire codec for ``ContentSourceListSeriesParams`` (0 data words, 1 pointers)."""


def _write_content_source_list_series_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _entity_listing_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_list_series_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _entity_listing_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_list_series_results_codec = _Codec(0, 1, _write_content_source_list_series_results, _read_content_source_list_series_results)
"""Wire codec for ``ContentSourceListSeriesResults`` (0 data words, 1 pointers)."""


def _write_content_source_list_contributor_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _list_contributor_params_codec.write(s.init_struct(0, 2, 3), v["params"], caps)


def _read_content_source_list_contributor_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _list_contributor_params_codec.read(s.get_struct(0, 2, 3), caps),
    }


_content_source_list_contributor_params_codec = _Codec(0, 1, _write_content_source_list_contributor_params, _read_content_source_list_contributor_params)
"""Wire codec for ``ContentSourceListContributorParams`` (0 data words, 1 pointers)."""


def _write_content_source_list_contributor_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _entity_listing_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_list_contributor_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _entity_listing_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_list_contributor_results_codec = _Codec(0, 1, _write_content_source_list_contributor_results, _read_content_source_list_contributor_results)
"""Wire codec for ``ContentSourceListContributorResults`` (0 data words, 1 pointers)."""


def _write_content_source_list_feeds_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_content_source_list_feeds_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_content_source_list_feeds_params_codec = _Codec(0, 0, _write_content_source_list_feeds_params, _read_content_source_list_feeds_params)
"""Wire codec for ``ContentSourceListFeedsParams`` (0 data words, 0 pointers)."""


def _write_content_source_list_feeds_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _feed_list_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_list_feeds_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _feed_list_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_list_feeds_results_codec = _Codec(0, 1, _write_content_source_list_feeds_results, _read_content_source_list_feeds_results)
"""Wire codec for ``ContentSourceListFeedsResults`` (0 data words, 1 pointers)."""


def _write_content_source_read_feed_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _read_feed_params_codec.write(s.init_struct(0, 1, 3), v["params"], caps)


def _read_content_source_read_feed_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _read_feed_params_codec.read(s.get_struct(0, 1, 3), caps),
    }


_content_source_read_feed_params_codec = _Codec(0, 1, _write_content_source_read_feed_params, _read_content_source_read_feed_params)
"""Wire codec for ``ContentSourceReadFeedParams`` (0 data words, 1 pointers)."""


def _write_content_source_read_feed_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _feed_page_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_read_feed_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _feed_page_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_read_feed_results_codec = _Codec(0, 1, _write_content_source_read_feed_results, _read_content_source_read_feed_results)
"""Wire codec for ``ContentSourceReadFeedResults`` (0 data words, 1 pointers)."""


def _write_content_source_read_personal_state_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _read_personal_state_params_codec.write(s.init_struct(0, 0, 7), v["params"], caps)


def _read_content_source_read_personal_state_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _read_personal_state_params_codec.read(s.get_struct(0, 0, 7), caps),
    }


_content_source_read_personal_state_params_codec = _Codec(0, 1, _write_content_source_read_personal_state_params, _read_content_source_read_personal_state_params)
"""Wire codec for ``ContentSourceReadPersonalStateParams`` (0 data words, 1 pointers)."""


def _write_content_source_read_personal_state_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _read_personal_state_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_read_personal_state_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _read_personal_state_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_read_personal_state_results_codec = _Codec(0, 1, _write_content_source_read_personal_state_results, _read_content_source_read_personal_state_results)
"""Wire codec for ``ContentSourceReadPersonalStateResults`` (0 data words, 1 pointers)."""


def _write_content_source_write_personal_state_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _write_personal_state_params_codec.write(s.init_struct(0, 0, 3), v["params"], caps)


def _read_content_source_write_personal_state_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _write_personal_state_params_codec.read(s.get_struct(0, 0, 3), caps),
    }


_content_source_write_personal_state_params_codec = _Codec(0, 1, _write_content_source_write_personal_state_params, _read_content_source_write_personal_state_params)
"""Wire codec for ``ContentSourceWritePersonalStateParams`` (0 data words, 1 pointers)."""


def _write_content_source_write_personal_state_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _write_personal_state_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_write_personal_state_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _write_personal_state_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_write_personal_state_results_codec = _Codec(0, 1, _write_content_source_write_personal_state_results, _read_content_source_write_personal_state_results)
"""Wire codec for ``ContentSourceWritePersonalStateResults`` (0 data words, 1 pointers)."""


def _write_content_source_list_wanted_titles_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _list_wanted_titles_params_codec.write(s.init_struct(0, 0, 3), v["params"], caps)


def _read_content_source_list_wanted_titles_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _list_wanted_titles_params_codec.read(s.get_struct(0, 0, 3), caps),
    }


_content_source_list_wanted_titles_params_codec = _Codec(0, 1, _write_content_source_list_wanted_titles_params, _read_content_source_list_wanted_titles_params)
"""Wire codec for ``ContentSourceListWantedTitlesParams`` (0 data words, 1 pointers)."""


def _write_content_source_list_wanted_titles_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _wanted_titles_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_content_source_list_wanted_titles_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _wanted_titles_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_content_source_list_wanted_titles_results_codec = _Codec(0, 1, _write_content_source_list_wanted_titles_results, _read_content_source_list_wanted_titles_results)
"""Wire codec for ``ContentSourceListWantedTitlesResults`` (0 data words, 1 pointers)."""


def _write_remote_library_health_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_remote_library_health_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_remote_library_health_params_codec = _Codec(0, 0, _write_remote_library_health_params, _read_remote_library_health_params)
"""Wire codec for ``RemoteLibraryHealthParams`` (0 data words, 0 pointers)."""


def _write_remote_library_health_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _health_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_remote_library_health_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _health_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_remote_library_health_results_codec = _Codec(0, 1, _write_remote_library_health_results, _read_remote_library_health_results)
"""Wire codec for ``RemoteLibraryHealthResults`` (0 data words, 1 pointers)."""


def _write_remote_library_start_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_remote_library_start_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_remote_library_start_params_codec = _Codec(0, 0, _write_remote_library_start_params, _read_remote_library_start_params)
"""Wire codec for ``RemoteLibraryStartParams`` (0 data words, 0 pointers)."""


def _write_remote_library_start_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_remote_library_start_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_remote_library_start_results_codec = _Codec(0, 1, _write_remote_library_start_results, _read_remote_library_start_results)
"""Wire codec for ``RemoteLibraryStartResults`` (0 data words, 1 pointers)."""


def _write_remote_library_stop_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_remote_library_stop_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_remote_library_stop_params_codec = _Codec(0, 0, _write_remote_library_stop_params, _read_remote_library_stop_params)
"""Wire codec for ``RemoteLibraryStopParams`` (0 data words, 0 pointers)."""


def _write_remote_library_stop_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_remote_library_stop_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_remote_library_stop_results_codec = _Codec(0, 1, _write_remote_library_stop_results, _read_remote_library_stop_results)
"""Wire codec for ``RemoteLibraryStopResults`` (0 data words, 1 pointers)."""


def _write_remote_library_diagnose_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_remote_library_diagnose_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_remote_library_diagnose_params_codec = _Codec(0, 0, _write_remote_library_diagnose_params, _read_remote_library_diagnose_params)
"""Wire codec for ``RemoteLibraryDiagnoseParams`` (0 data words, 0 pointers)."""


def _write_remote_library_diagnose_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _diagnose_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_remote_library_diagnose_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _diagnose_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_remote_library_diagnose_results_codec = _Codec(0, 1, _write_remote_library_diagnose_results, _read_remote_library_diagnose_results)
"""Wire codec for ``RemoteLibraryDiagnoseResults`` (0 data words, 1 pointers)."""


def _write_remote_library_scan_library_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _scan_library_params_codec.write(s.init_struct(0, 1, 0), v["params"], caps)


def _read_remote_library_scan_library_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _scan_library_params_codec.read(s.get_struct(0, 1, 0), caps),
    }


_remote_library_scan_library_params_codec = _Codec(0, 1, _write_remote_library_scan_library_params, _read_remote_library_scan_library_params)
"""Wire codec for ``RemoteLibraryScanLibraryParams`` (0 data words, 1 pointers)."""


def _write_remote_library_scan_library_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_remote_library_scan_library_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_remote_library_scan_library_results_codec = _Codec(0, 1, _write_remote_library_scan_library_results, _read_remote_library_scan_library_results)
"""Wire codec for ``RemoteLibraryScanLibraryResults`` (0 data words, 1 pointers)."""


def _write_remote_library_sync_listening_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_remote_library_sync_listening_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_remote_library_sync_listening_params_codec = _Codec(0, 0, _write_remote_library_sync_listening_params, _read_remote_library_sync_listening_params)
"""Wire codec for ``RemoteLibrarySyncListeningParams`` (0 data words, 0 pointers)."""


def _write_remote_library_sync_listening_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _sync_listening_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_remote_library_sync_listening_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _sync_listening_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_remote_library_sync_listening_results_codec = _Codec(0, 1, _write_remote_library_sync_listening_results, _read_remote_library_sync_listening_results)
"""Wire codec for ``RemoteLibrarySyncListeningResults`` (0 data words, 1 pointers)."""


def _write_remote_library_poll_events_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _event_poll_params_codec.write(s.init_struct(0, 1, 0), v["params"], caps)


def _read_remote_library_poll_events_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _event_poll_params_codec.read(s.get_struct(0, 1, 0), caps),
    }


_remote_library_poll_events_params_codec = _Codec(0, 1, _write_remote_library_poll_events_params, _read_remote_library_poll_events_params)
"""Wire codec for ``RemoteLibraryPollEventsParams`` (0 data words, 1 pointers)."""


def _write_remote_library_poll_events_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _event_poll_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_remote_library_poll_events_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _event_poll_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_remote_library_poll_events_results_codec = _Codec(0, 1, _write_remote_library_poll_events_results, _read_remote_library_poll_events_results)
"""Wire codec for ``RemoteLibraryPollEventsResults`` (0 data words, 1 pointers)."""


def _write_remote_library_ack_events_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _event_ack_params_codec.write(s.init_struct(0, 0, 1), v["params"], caps)


def _read_remote_library_ack_events_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _event_ack_params_codec.read(s.get_struct(0, 0, 1), caps),
    }


_remote_library_ack_events_params_codec = _Codec(0, 1, _write_remote_library_ack_events_params, _read_remote_library_ack_events_params)
"""Wire codec for ``RemoteLibraryAckEventsParams`` (0 data words, 1 pointers)."""


def _write_remote_library_ack_events_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_remote_library_ack_events_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_remote_library_ack_events_results_codec = _Codec(0, 1, _write_remote_library_ack_events_results, _read_remote_library_ack_events_results)
"""Wire codec for ``RemoteLibraryAckEventsResults`` (0 data words, 1 pointers)."""


def _write_remote_library_listening_sessions_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _listening_sessions_params_codec.write(s.init_struct(0, 0, 1), v["params"], caps)


def _read_remote_library_listening_sessions_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _listening_sessions_params_codec.read(s.get_struct(0, 0, 1), caps),
    }


_remote_library_listening_sessions_params_codec = _Codec(0, 1, _write_remote_library_listening_sessions_params, _read_remote_library_listening_sessions_params)
"""Wire codec for ``RemoteLibraryListeningSessionsParams`` (0 data words, 1 pointers)."""


def _write_remote_library_listening_sessions_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _listening_sessions_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_remote_library_listening_sessions_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _listening_sessions_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_remote_library_listening_sessions_results_codec = _Codec(0, 1, _write_remote_library_listening_sessions_results, _read_remote_library_listening_sessions_results)
"""Wire codec for ``RemoteLibraryListeningSessionsResults`` (0 data words, 1 pointers)."""


def _write_plugin_cli_describe_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_plugin_cli_describe_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_plugin_cli_describe_params_codec = _Codec(0, 0, _write_plugin_cli_describe_params, _read_plugin_cli_describe_params)
"""Wire codec for ``PluginCliDescribeParams`` (0 data words, 0 pointers)."""


def _write_plugin_cli_describe_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _cli_schema_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_plugin_cli_describe_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _cli_schema_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_plugin_cli_describe_results_codec = _Codec(0, 1, _write_plugin_cli_describe_results, _read_plugin_cli_describe_results)
"""Wire codec for ``PluginCliDescribeResults`` (0 data words, 1 pointers)."""


def _write_plugin_cli_invoke_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _cli_invoke_params_codec.write(s.init_struct(0, 0, 2), v["params"], caps)


def _read_plugin_cli_invoke_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _cli_invoke_params_codec.read(s.get_struct(0, 0, 2), caps),
    }


_plugin_cli_invoke_params_codec = _Codec(0, 1, _write_plugin_cli_invoke_params, _read_plugin_cli_invoke_params)
"""Wire codec for ``PluginCliInvokeParams`` (0 data words, 1 pointers)."""


def _write_plugin_cli_invoke_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _cli_invoke_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_plugin_cli_invoke_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _cli_invoke_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_plugin_cli_invoke_results_codec = _Codec(0, 1, _write_plugin_cli_invoke_results, _read_plugin_cli_invoke_results)
"""Wire codec for ``PluginCliInvokeResults`` (0 data words, 1 pointers)."""


def _write_oidc_clients_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_oidc_clients_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_oidc_clients_params_codec = _Codec(0, 0, _write_oidc_clients_params, _read_oidc_clients_params)
"""Wire codec for ``OidcClientsParams`` (0 data words, 0 pointers)."""


def _write_oidc_clients_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _oidc_clients_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_oidc_clients_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _oidc_clients_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_oidc_clients_results_codec = _Codec(0, 1, _write_oidc_clients_results, _read_oidc_clients_results)
"""Wire codec for ``OidcClientsResults`` (0 data words, 1 pointers)."""


def _write_oidc_authenticate_user_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _authenticate_user_params_codec.write(s.init_struct(0, 0, 2), v["params"], caps)


def _read_oidc_authenticate_user_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _authenticate_user_params_codec.read(s.get_struct(0, 0, 2), caps),
    }


_oidc_authenticate_user_params_codec = _Codec(0, 1, _write_oidc_authenticate_user_params, _read_oidc_authenticate_user_params)
"""Wire codec for ``OidcAuthenticateUserParams`` (0 data words, 1 pointers)."""


def _write_oidc_authenticate_user_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _external_user_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_oidc_authenticate_user_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _external_user_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_oidc_authenticate_user_results_codec = _Codec(0, 1, _write_oidc_authenticate_user_results, _read_oidc_authenticate_user_results)
"""Wire codec for ``OidcAuthenticateUserResults`` (0 data words, 1 pointers)."""


def _write_metadata_provider_health_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_metadata_provider_health_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_metadata_provider_health_params_codec = _Codec(0, 0, _write_metadata_provider_health_params, _read_metadata_provider_health_params)
"""Wire codec for ``MetadataProviderHealthParams`` (0 data words, 0 pointers)."""


def _write_metadata_provider_health_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _health_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_metadata_provider_health_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _health_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_metadata_provider_health_results_codec = _Codec(0, 1, _write_metadata_provider_health_results, _read_metadata_provider_health_results)
"""Wire codec for ``MetadataProviderHealthResults`` (0 data words, 1 pointers)."""


def _write_metadata_provider_lookup_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _metadata_lookup_params_codec.write(s.init_struct(0, 1, 3), v["params"], caps)


def _read_metadata_provider_lookup_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _metadata_lookup_params_codec.read(s.get_struct(0, 1, 3), caps),
    }


_metadata_provider_lookup_params_codec = _Codec(0, 1, _write_metadata_provider_lookup_params, _read_metadata_provider_lookup_params)
"""Wire codec for ``MetadataProviderLookupParams`` (0 data words, 1 pointers)."""


def _write_metadata_provider_lookup_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _metadata_records_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_metadata_provider_lookup_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _metadata_records_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_metadata_provider_lookup_results_codec = _Codec(0, 1, _write_metadata_provider_lookup_results, _read_metadata_provider_lookup_results)
"""Wire codec for ``MetadataProviderLookupResults`` (0 data words, 1 pointers)."""


def _write_metadata_provider_search_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _metadata_search_params_codec.write(s.init_struct(0, 1, 5), v["params"], caps)


def _read_metadata_provider_search_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _metadata_search_params_codec.read(s.get_struct(0, 1, 5), caps),
    }


_metadata_provider_search_params_codec = _Codec(0, 1, _write_metadata_provider_search_params, _read_metadata_provider_search_params)
"""Wire codec for ``MetadataProviderSearchParams`` (0 data words, 1 pointers)."""


def _write_metadata_provider_search_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _metadata_records_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_metadata_provider_search_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _metadata_records_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_metadata_provider_search_results_codec = _Codec(0, 1, _write_metadata_provider_search_results, _read_metadata_provider_search_results)
"""Wire codec for ``MetadataProviderSearchResults`` (0 data words, 1 pointers)."""


def _write_metadata_provider_chapters_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _metadata_chapters_params_codec.write(s.init_struct(0, 0, 3), v["params"], caps)


def _read_metadata_provider_chapters_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _metadata_chapters_params_codec.read(s.get_struct(0, 0, 3), caps),
    }


_metadata_provider_chapters_params_codec = _Codec(0, 1, _write_metadata_provider_chapters_params, _read_metadata_provider_chapters_params)
"""Wire codec for ``MetadataProviderChaptersParams`` (0 data words, 1 pointers)."""


def _write_metadata_provider_chapters_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _metadata_chapters_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_metadata_provider_chapters_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _metadata_chapters_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_metadata_provider_chapters_results_codec = _Codec(0, 1, _write_metadata_provider_chapters_results, _read_metadata_provider_chapters_results)
"""Wire codec for ``MetadataProviderChaptersResults`` (0 data words, 1 pointers)."""


def _write_metadata_provider_editions_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _metadata_editions_params_codec.write(s.init_struct(0, 0, 3), v["params"], caps)


def _read_metadata_provider_editions_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _metadata_editions_params_codec.read(s.get_struct(0, 0, 3), caps),
    }


_metadata_provider_editions_params_codec = _Codec(0, 1, _write_metadata_provider_editions_params, _read_metadata_provider_editions_params)
"""Wire codec for ``MetadataProviderEditionsParams`` (0 data words, 1 pointers)."""


def _write_metadata_provider_editions_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _metadata_editions_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_metadata_provider_editions_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _metadata_editions_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_metadata_provider_editions_results_codec = _Codec(0, 1, _write_metadata_provider_editions_results, _read_metadata_provider_editions_results)
"""Wire codec for ``MetadataProviderEditionsResults`` (0 data words, 1 pointers)."""


def _write_metadata_provider_passages_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _metadata_passages_params_codec.write(s.init_struct(0, 0, 2), v["params"], caps)


def _read_metadata_provider_passages_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _metadata_passages_params_codec.read(s.get_struct(0, 0, 2), caps),
    }


_metadata_provider_passages_params_codec = _Codec(0, 1, _write_metadata_provider_passages_params, _read_metadata_provider_passages_params)
"""Wire codec for ``MetadataProviderPassagesParams`` (0 data words, 1 pointers)."""


def _write_metadata_provider_passages_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _metadata_passages_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_metadata_provider_passages_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _metadata_passages_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_metadata_provider_passages_results_codec = _Codec(0, 1, _write_metadata_provider_passages_results, _read_metadata_provider_passages_results)
"""Wire codec for ``MetadataProviderPassagesResults`` (0 data words, 1 pointers)."""


def _write_metadata_provider_person_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _metadata_person_params_codec.write(s.init_struct(0, 0, 5), v["params"], caps)


def _read_metadata_provider_person_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _metadata_person_params_codec.read(s.get_struct(0, 0, 5), caps),
    }


_metadata_provider_person_params_codec = _Codec(0, 1, _write_metadata_provider_person_params, _read_metadata_provider_person_params)
"""Wire codec for ``MetadataProviderPersonParams`` (0 data words, 1 pointers)."""


def _write_metadata_provider_person_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _metadata_person_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_metadata_provider_person_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _metadata_person_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_metadata_provider_person_results_codec = _Codec(0, 1, _write_metadata_provider_person_results, _read_metadata_provider_person_results)
"""Wire codec for ``MetadataProviderPersonResults`` (0 data words, 1 pointers)."""


def _write_media_downloader_health_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_media_downloader_health_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_media_downloader_health_params_codec = _Codec(0, 0, _write_media_downloader_health_params, _read_media_downloader_health_params)
"""Wire codec for ``MediaDownloaderHealthParams`` (0 data words, 0 pointers)."""


def _write_media_downloader_health_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _health_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_media_downloader_health_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _health_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_media_downloader_health_results_codec = _Codec(0, 1, _write_media_downloader_health_results, _read_media_downloader_health_results)
"""Wire codec for ``MediaDownloaderHealthResults`` (0 data words, 1 pointers)."""


def _write_media_downloader_download_media_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _media_download_params_codec.write(s.init_struct(0, 3, 2), v["params"], caps)
    if v.get("sink") is not None:
        if v["sink"] is not None:
            s.set_cap(1, caps.export_cap(v["sink"]))


def _read_media_downloader_download_media_params(s: _StructReader, caps: _CapTable) -> Any:
    out: dict[str, Any] = {
        "params": _media_download_params_codec.read(s.get_struct(0, 3, 2), caps),
    }
    sink = caps.import_cap(s.get_cap_index(1))
    if not (sink is None):
        out["sink"] = sink
    return out


_media_downloader_download_media_params_codec = _Codec(0, 2, _write_media_downloader_download_media_params, _read_media_downloader_download_media_params)
"""Wire codec for ``MediaDownloaderDownloadMediaParams`` (0 data words, 2 pointers)."""


def _write_media_downloader_download_media_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _download_results_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_media_downloader_download_media_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _download_results_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_media_downloader_download_media_results_codec = _Codec(0, 1, _write_media_downloader_download_media_results, _read_media_downloader_download_media_results)
"""Wire codec for ``MediaDownloaderDownloadMediaResults`` (0 data words, 1 pointers)."""


def _write_metadata_files_health_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_metadata_files_health_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_metadata_files_health_params_codec = _Codec(0, 0, _write_metadata_files_health_params, _read_metadata_files_health_params)
"""Wire codec for ``MetadataFilesHealthParams`` (0 data words, 0 pointers)."""


def _write_metadata_files_health_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _health_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_metadata_files_health_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _health_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_metadata_files_health_results_codec = _Codec(0, 1, _write_metadata_files_health_results, _read_metadata_files_health_results)
"""Wire codec for ``MetadataFilesHealthResults`` (0 data words, 1 pointers)."""


def _write_metadata_files_parse_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _metadata_file_parse_params_codec.write(s.init_struct(0, 0, 3), v["params"], caps)


def _read_metadata_files_parse_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _metadata_file_parse_params_codec.read(s.get_struct(0, 0, 3), caps),
    }


_metadata_files_parse_params_codec = _Codec(0, 1, _write_metadata_files_parse_params, _read_metadata_files_parse_params)
"""Wire codec for ``MetadataFilesParseParams`` (0 data words, 1 pointers)."""


def _write_metadata_files_parse_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _metadata_file_parse_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_metadata_files_parse_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _metadata_file_parse_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_metadata_files_parse_results_codec = _Codec(0, 1, _write_metadata_files_parse_results, _read_metadata_files_parse_results)
"""Wire codec for ``MetadataFilesParseResults`` (0 data words, 1 pointers)."""


def _write_metadata_files_render_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _metadata_file_render_params_codec.write(s.init_struct(0, 0, 5), v["params"], caps)


def _read_metadata_files_render_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _metadata_file_render_params_codec.read(s.get_struct(0, 0, 5), caps),
    }


_metadata_files_render_params_codec = _Codec(0, 1, _write_metadata_files_render_params, _read_metadata_files_render_params)
"""Wire codec for ``MetadataFilesRenderParams`` (0 data words, 1 pointers)."""


def _write_metadata_files_render_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _metadata_file_render_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_metadata_files_render_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _metadata_file_render_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_metadata_files_render_results_codec = _Codec(0, 1, _write_metadata_files_render_results, _read_metadata_files_render_results)
"""Wire codec for ``MetadataFilesRenderResults`` (0 data words, 1 pointers)."""


def _write_notifier_health_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_notifier_health_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_notifier_health_params_codec = _Codec(0, 0, _write_notifier_health_params, _read_notifier_health_params)
"""Wire codec for ``NotifierHealthParams`` (0 data words, 0 pointers)."""


def _write_notifier_health_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _health_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_notifier_health_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _health_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_notifier_health_results_codec = _Codec(0, 1, _write_notifier_health_results, _read_notifier_health_results)
"""Wire codec for ``NotifierHealthResults`` (0 data words, 1 pointers)."""


def _write_notifier_send_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _notify_send_params_codec.write(s.init_struct(0, 0, 4), v["params"], caps)


def _read_notifier_send_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _notify_send_params_codec.read(s.get_struct(0, 0, 4), caps),
    }


_notifier_send_params_codec = _Codec(0, 1, _write_notifier_send_params, _read_notifier_send_params)
"""Wire codec for ``NotifierSendParams`` (0 data words, 1 pointers)."""


def _write_notifier_send_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _notify_send_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_notifier_send_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _notify_send_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_notifier_send_results_codec = _Codec(0, 1, _write_notifier_send_results, _read_notifier_send_results)
"""Wire codec for ``NotifierSendResults`` (0 data words, 1 pointers)."""


def _write_notifier_validate_destination_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _notify_validate_params_codec.write(s.init_struct(0, 0, 1), v["params"], caps)


def _read_notifier_validate_destination_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _notify_validate_params_codec.read(s.get_struct(0, 0, 1), caps),
    }


_notifier_validate_destination_params_codec = _Codec(0, 1, _write_notifier_validate_destination_params, _read_notifier_validate_destination_params)
"""Wire codec for ``NotifierValidateDestinationParams`` (0 data words, 1 pointers)."""


def _write_notifier_validate_destination_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _notify_validate_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_notifier_validate_destination_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _notify_validate_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_notifier_validate_destination_results_codec = _Codec(0, 1, _write_notifier_validate_destination_results, _read_notifier_validate_destination_results)
"""Wire codec for ``NotifierValidateDestinationResults`` (0 data words, 1 pointers)."""


def _write_notifier_check_deliverability_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _notify_deliverability_params_codec.write(s.init_struct(0, 0, 2), v["params"], caps)


def _read_notifier_check_deliverability_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _notify_deliverability_params_codec.read(s.get_struct(0, 0, 2), caps),
    }


_notifier_check_deliverability_params_codec = _Codec(0, 1, _write_notifier_check_deliverability_params, _read_notifier_check_deliverability_params)
"""Wire codec for ``NotifierCheckDeliverabilityParams`` (0 data words, 1 pointers)."""


def _write_notifier_check_deliverability_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _notify_deliverability_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_notifier_check_deliverability_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _notify_deliverability_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_notifier_check_deliverability_results_codec = _Codec(0, 1, _write_notifier_check_deliverability_results, _read_notifier_check_deliverability_results)
"""Wire codec for ``NotifierCheckDeliverabilityResults`` (0 data words, 1 pointers)."""


def _write_notification_raiser_raise_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _notify_raise_params_codec.write(s.init_struct(0, 1, 6), v["params"], caps)


def _read_notification_raiser_raise_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _notify_raise_params_codec.read(s.get_struct(0, 1, 6), caps),
    }


_notification_raiser_raise_params_codec = _Codec(0, 1, _write_notification_raiser_raise_params, _read_notification_raiser_raise_params)
"""Wire codec for ``NotificationRaiserRaiseParams`` (0 data words, 1 pointers)."""


def _write_notification_raiser_raise_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _notify_raise_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_notification_raiser_raise_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _notify_raise_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_notification_raiser_raise_results_codec = _Codec(0, 1, _write_notification_raiser_raise_results, _read_notification_raiser_raise_results)
"""Wire codec for ``NotificationRaiserRaiseResults`` (0 data words, 1 pointers)."""


def _write_notification_raiser_report_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _notify_report_params_codec.write(s.init_struct(0, 0, 1), v["params"], caps)


def _read_notification_raiser_report_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _notify_report_params_codec.read(s.get_struct(0, 0, 1), caps),
    }


_notification_raiser_report_params_codec = _Codec(0, 1, _write_notification_raiser_report_params, _read_notification_raiser_report_params)
"""Wire codec for ``NotificationRaiserReportParams`` (0 data words, 1 pointers)."""


def _write_notification_raiser_report_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _notify_report_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_notification_raiser_report_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _notify_report_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_notification_raiser_report_results_codec = _Codec(0, 1, _write_notification_raiser_report_results, _read_notification_raiser_report_results)
"""Wire codec for ``NotificationRaiserReportResults`` (0 data words, 1 pointers)."""


def _write_ai_models_health_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_ai_models_health_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_ai_models_health_params_codec = _Codec(0, 0, _write_ai_models_health_params, _read_ai_models_health_params)
"""Wire codec for ``AiModelsHealthParams`` (0 data words, 0 pointers)."""


def _write_ai_models_health_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _health_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_ai_models_health_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _health_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_ai_models_health_results_codec = _Codec(0, 1, _write_ai_models_health_results, _read_ai_models_health_results)
"""Wire codec for ``AiModelsHealthResults`` (0 data words, 1 pointers)."""


def _write_ai_models_models_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_ai_models_models_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_ai_models_models_params_codec = _Codec(0, 0, _write_ai_models_models_params, _read_ai_models_models_params)
"""Wire codec for ``AiModelsModelsParams`` (0 data words, 0 pointers)."""


def _write_ai_models_models_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _ai_models_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_ai_models_models_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _ai_models_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_ai_models_models_results_codec = _Codec(0, 1, _write_ai_models_models_results, _read_ai_models_models_results)
"""Wire codec for ``AiModelsModelsResults`` (0 data words, 1 pointers)."""


def _write_ai_models_run_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _ai_run_params_codec.write(s.init_struct(0, 0, 2), v["params"], caps)


def _read_ai_models_run_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _ai_run_params_codec.read(s.get_struct(0, 0, 2), caps),
    }


_ai_models_run_params_codec = _Codec(0, 1, _write_ai_models_run_params, _read_ai_models_run_params)
"""Wire codec for ``AiModelsRunParams`` (0 data words, 1 pointers)."""


def _write_ai_models_run_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _ai_run_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_ai_models_run_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _ai_run_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_ai_models_run_results_codec = _Codec(0, 1, _write_ai_models_run_results, _read_ai_models_run_results)
"""Wire codec for ``AiModelsRunResults`` (0 data words, 1 pointers)."""


def _write_ai_runner_run_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _ai_run_params_codec.write(s.init_struct(0, 0, 2), v["params"], caps)


def _read_ai_runner_run_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _ai_run_params_codec.read(s.get_struct(0, 0, 2), caps),
    }


_ai_runner_run_params_codec = _Codec(0, 1, _write_ai_runner_run_params, _read_ai_runner_run_params)
"""Wire codec for ``AiRunnerRunParams`` (0 data words, 1 pointers)."""


def _write_ai_runner_run_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _ai_run_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_ai_runner_run_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _ai_run_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_ai_runner_run_results_codec = _Codec(0, 1, _write_ai_runner_run_results, _read_ai_runner_run_results)
"""Wire codec for ``AiRunnerRunResults`` (0 data words, 1 pointers)."""


def _write_activity_list_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _activity_query_codec.write(s.init_struct(0, 1, 3), v["params"], caps)


def _read_activity_list_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _activity_query_codec.read(s.get_struct(0, 1, 3), caps),
    }


_activity_list_params_codec = _Codec(0, 1, _write_activity_list_params, _read_activity_list_params)
"""Wire codec for ``ActivityListParams`` (0 data words, 1 pointers)."""


def _write_activity_list_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _activity_list_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_activity_list_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _activity_list_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_activity_list_results_codec = _Codec(0, 1, _write_activity_list_results, _read_activity_list_results)
"""Wire codec for ``ActivityListResults`` (0 data words, 1 pointers)."""


def _write_activity_change_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _activity_edit_codec.write(s.init_struct(0, 0, 2), v["params"], caps)


def _read_activity_change_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _activity_edit_codec.read(s.get_struct(0, 0, 2), caps),
    }


_activity_change_params_codec = _Codec(0, 1, _write_activity_change_params, _read_activity_change_params)
"""Wire codec for ``ActivityChangeParams`` (0 data words, 1 pointers)."""


def _write_activity_change_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _activity_change_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_activity_change_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _activity_change_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_activity_change_results_codec = _Codec(0, 1, _write_activity_change_results, _read_activity_change_results)
"""Wire codec for ``ActivityChangeResults`` (0 data words, 1 pointers)."""


def _write_patrons_list_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _patron_list_params_codec.write(s.init_struct(0, 1, 1), v["params"], caps)


def _read_patrons_list_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _patron_list_params_codec.read(s.get_struct(0, 1, 1), caps),
    }


_patrons_list_params_codec = _Codec(0, 1, _write_patrons_list_params, _read_patrons_list_params)
"""Wire codec for ``PatronsListParams`` (0 data words, 1 pointers)."""


def _write_patrons_list_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _patron_list_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_patrons_list_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _patron_list_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_patrons_list_results_codec = _Codec(0, 1, _write_patrons_list_results, _read_patrons_list_results)
"""Wire codec for ``PatronsListResults`` (0 data words, 1 pointers)."""


def _write_patrons_link_url_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _patron_link_params_codec.write(s.init_struct(0, 0, 2), v["params"], caps)


def _read_patrons_link_url_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _patron_link_params_codec.read(s.get_struct(0, 0, 2), caps),
    }


_patrons_link_url_params_codec = _Codec(0, 1, _write_patrons_link_url_params, _read_patrons_link_url_params)
"""Wire codec for ``PatronsLinkUrlParams`` (0 data words, 1 pointers)."""


def _write_patrons_link_url_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _patron_link_url_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_patrons_link_url_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _patron_link_url_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_patrons_link_url_results_codec = _Codec(0, 1, _write_patrons_link_url_results, _read_patrons_link_url_results)
"""Wire codec for ``PatronsLinkUrlResults`` (0 data words, 1 pointers)."""


def _write_patrons_linked_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["externalId"])


def _read_patrons_linked_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "externalId": s.get_text(0),
    }


_patrons_linked_params_codec = _Codec(0, 1, _write_patrons_linked_params, _read_patrons_linked_params)
"""Wire codec for ``PatronsLinkedParams`` (0 data words, 1 pointers)."""


def _write_patrons_linked_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _patron_linked_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_patrons_linked_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _patron_linked_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_patrons_linked_results_codec = _Codec(0, 1, _write_patrons_linked_results, _read_patrons_linked_results)
"""Wire codec for ``PatronsLinkedResults`` (0 data words, 1 pointers)."""


def _write_patrons_unlink_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["externalId"])


def _read_patrons_unlink_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "externalId": s.get_text(0),
    }


_patrons_unlink_params_codec = _Codec(0, 1, _write_patrons_unlink_params, _read_patrons_unlink_params)
"""Wire codec for ``PatronsUnlinkParams`` (0 data words, 1 pointers)."""


def _write_patrons_unlink_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_patrons_unlink_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_patrons_unlink_results_codec = _Codec(0, 1, _write_patrons_unlink_results, _read_patrons_unlink_results)
"""Wire codec for ``PatronsUnlinkResults`` (0 data words, 1 pointers)."""


def _write_patrons_redeem_code_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _redeem_code_params_codec.write(s.init_struct(0, 1, 4), v["params"], caps)


def _read_patrons_redeem_code_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _redeem_code_params_codec.read(s.get_struct(0, 1, 4), caps),
    }


_patrons_redeem_code_params_codec = _Codec(0, 1, _write_patrons_redeem_code_params, _read_patrons_redeem_code_params)
"""Wire codec for ``PatronsRedeemCodeParams`` (0 data words, 1 pointers)."""


def _write_patrons_redeem_code_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _redeem_code_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_patrons_redeem_code_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _redeem_code_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_patrons_redeem_code_results_codec = _Codec(0, 1, _write_patrons_redeem_code_results, _read_patrons_redeem_code_results)
"""Wire codec for ``PatronsRedeemCodeResults`` (0 data words, 1 pointers)."""


def _write_library_search_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _book_search_codec.write(s.init_struct(0, 1, 3), v["params"], caps)


def _read_library_search_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _book_search_codec.read(s.get_struct(0, 1, 3), caps),
    }


_library_search_params_codec = _Codec(0, 1, _write_library_search_params, _read_library_search_params)
"""Wire codec for ``LibrarySearchParams`` (0 data words, 1 pointers)."""


def _write_library_search_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _book_page_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_library_search_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _book_page_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_library_search_results_codec = _Codec(0, 1, _write_library_search_results, _read_library_search_results)
"""Wire codec for ``LibrarySearchResults`` (0 data words, 1 pointers)."""


def _write_library_get_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _book_lookup_codec.write(s.init_struct(0, 0, 2), v["params"], caps)


def _read_library_get_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _book_lookup_codec.read(s.get_struct(0, 0, 2), caps),
    }


_library_get_params_codec = _Codec(0, 1, _write_library_get_params, _read_library_get_params)
"""Wire codec for ``LibraryGetParams`` (0 data words, 1 pointers)."""


def _write_library_get_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _library_book_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_library_get_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _library_book_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_library_get_results_codec = _Codec(0, 1, _write_library_get_results, _read_library_get_results)
"""Wire codec for ``LibraryGetResults`` (0 data words, 1 pointers)."""


def _write_library_names_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _name_query_codec.write(s.init_struct(0, 1, 2), v["params"], caps)


def _read_library_names_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _name_query_codec.read(s.get_struct(0, 1, 2), caps),
    }


_library_names_params_codec = _Codec(0, 1, _write_library_names_params, _read_library_names_params)
"""Wire codec for ``LibraryNamesParams`` (0 data words, 1 pointers)."""


def _write_library_names_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _name_page_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_library_names_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _name_page_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_library_names_results_codec = _Codec(0, 1, _write_library_names_results, _read_library_names_results)
"""Wire codec for ``LibraryNamesResults`` (0 data words, 1 pointers)."""


def _write_library_downloads_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _download_query_codec.write(s.init_struct(0, 1, 2), v["params"], caps)


def _read_library_downloads_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _download_query_codec.read(s.get_struct(0, 1, 2), caps),
    }


_library_downloads_params_codec = _Codec(0, 1, _write_library_downloads_params, _read_library_downloads_params)
"""Wire codec for ``LibraryDownloadsParams`` (0 data words, 1 pointers)."""


def _write_library_downloads_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _download_page_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_library_downloads_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _download_page_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_library_downloads_results_codec = _Codec(0, 1, _write_library_downloads_results, _read_library_downloads_results)
"""Wire codec for ``LibraryDownloadsResults`` (0 data words, 1 pointers)."""


def _write_library_request_download_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _download_ask_codec.write(s.init_struct(0, 0, 2), v["params"], caps)


def _read_library_request_download_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _download_ask_codec.read(s.get_struct(0, 0, 2), caps),
    }


_library_request_download_params_codec = _Codec(0, 1, _write_library_request_download_params, _read_library_request_download_params)
"""Wire codec for ``LibraryRequestDownloadParams`` (0 data words, 1 pointers)."""


def _write_library_request_download_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _download_ask_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_library_request_download_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _download_ask_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_library_request_download_results_codec = _Codec(0, 1, _write_library_request_download_results, _read_library_request_download_results)
"""Wire codec for ``LibraryRequestDownloadResults`` (0 data words, 1 pointers)."""


def _write_library_holdings_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _holding_query_codec.write(s.init_struct(0, 1, 3), v["params"], caps)


def _read_library_holdings_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _holding_query_codec.read(s.get_struct(0, 1, 3), caps),
    }


_library_holdings_params_codec = _Codec(0, 1, _write_library_holdings_params, _read_library_holdings_params)
"""Wire codec for ``LibraryHoldingsParams`` (0 data words, 1 pointers)."""


def _write_library_holdings_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _holding_page_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_library_holdings_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _holding_page_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_library_holdings_results_codec = _Codec(0, 1, _write_library_holdings_results, _read_library_holdings_results)
"""Wire codec for ``LibraryHoldingsResults`` (0 data words, 1 pointers)."""


def _write_library_fingerprints_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _fingerprint_query_codec.write(s.init_struct(0, 1, 1), v["params"], caps)


def _read_library_fingerprints_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _fingerprint_query_codec.read(s.get_struct(0, 1, 1), caps),
    }


_library_fingerprints_params_codec = _Codec(0, 1, _write_library_fingerprints_params, _read_library_fingerprints_params)
"""Wire codec for ``LibraryFingerprintsParams`` (0 data words, 1 pointers)."""


def _write_library_fingerprints_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _fingerprint_page_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_library_fingerprints_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _fingerprint_page_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_library_fingerprints_results_codec = _Codec(0, 1, _write_library_fingerprints_results, _read_library_fingerprints_results)
"""Wire codec for ``LibraryFingerprintsResults`` (0 data words, 1 pointers)."""


def _write_library_fingerprint_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _fingerprint_read_codec.write(s.init_struct(0, 1, 1), v["params"], caps)


def _read_library_fingerprint_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _fingerprint_read_codec.read(s.get_struct(0, 1, 1), caps),
    }


_library_fingerprint_params_codec = _Codec(0, 1, _write_library_fingerprint_params, _read_library_fingerprint_params)
"""Wire codec for ``LibraryFingerprintParams`` (0 data words, 1 pointers)."""


def _write_library_fingerprint_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _fingerprint_bytes_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_library_fingerprint_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _fingerprint_bytes_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_library_fingerprint_results_codec = _Codec(0, 1, _write_library_fingerprint_results, _read_library_fingerprint_results)
"""Wire codec for ``LibraryFingerprintResults`` (0 data words, 1 pointers)."""


def _write_library_listings_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _listing_query_codec.write(s.init_struct(0, 1, 1), v["params"], caps)


def _read_library_listings_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _listing_query_codec.read(s.get_struct(0, 1, 1), caps),
    }


_library_listings_params_codec = _Codec(0, 1, _write_library_listings_params, _read_library_listings_params)
"""Wire codec for ``LibraryListingsParams`` (0 data words, 1 pointers)."""


def _write_library_listings_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _listing_page_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_library_listings_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _listing_page_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_library_listings_results_codec = _Codec(0, 1, _write_library_listings_results, _read_library_listings_results)
"""Wire codec for ``LibraryListingsResults`` (0 data words, 1 pointers)."""


def _write_discover_search_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _store_search_codec.write(s.init_struct(0, 1, 3), v["params"], caps)


def _read_discover_search_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _store_search_codec.read(s.get_struct(0, 1, 3), caps),
    }


_discover_search_params_codec = _Codec(0, 1, _write_discover_search_params, _read_discover_search_params)
"""Wire codec for ``DiscoverSearchParams`` (0 data words, 1 pointers)."""


def _write_discover_search_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _store_book_page_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_discover_search_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _store_book_page_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_discover_search_results_codec = _Codec(0, 1, _write_discover_search_results, _read_discover_search_results)
"""Wire codec for ``DiscoverSearchResults`` (0 data words, 1 pointers)."""


def _write_discover_shelves_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["patronId"])


def _read_discover_shelves_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "patronId": s.get_text(0),
    }


_discover_shelves_params_codec = _Codec(0, 1, _write_discover_shelves_params, _read_discover_shelves_params)
"""Wire codec for ``DiscoverShelvesParams`` (0 data words, 1 pointers)."""


def _write_discover_shelves_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _shelf_list_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_discover_shelves_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _shelf_list_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_discover_shelves_results_codec = _Codec(0, 1, _write_discover_shelves_results, _read_discover_shelves_results)
"""Wire codec for ``DiscoverShelvesResults`` (0 data words, 1 pointers)."""


def _write_discover_shelf_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _shelf_query_codec.write(s.init_struct(0, 1, 3), v["params"], caps)


def _read_discover_shelf_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _shelf_query_codec.read(s.get_struct(0, 1, 3), caps),
    }


_discover_shelf_params_codec = _Codec(0, 1, _write_discover_shelf_params, _read_discover_shelf_params)
"""Wire codec for ``DiscoverShelfParams`` (0 data words, 1 pointers)."""


def _write_discover_shelf_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _store_book_page_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_discover_shelf_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _store_book_page_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_discover_shelf_results_codec = _Codec(0, 1, _write_discover_shelf_results, _read_discover_shelf_results)
"""Wire codec for ``DiscoverShelfResults`` (0 data words, 1 pointers)."""


def _write_discover_matches_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("params") is not None:
        _match_query_codec.write(s.init_struct(0, 1, 2), v["params"], caps)


def _read_discover_matches_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "params": _match_query_codec.read(s.get_struct(0, 1, 2), caps),
    }


_discover_matches_params_codec = _Codec(0, 1, _write_discover_matches_params, _read_discover_matches_params)
"""Wire codec for ``DiscoverMatchesParams`` (0 data words, 1 pointers)."""


def _write_discover_matches_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _book_matches_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_discover_matches_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _book_matches_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_discover_matches_results_codec = _Codec(0, 1, _write_discover_matches_results, _read_discover_matches_results)
"""Wire codec for ``DiscoverMatchesResults`` (0 data words, 1 pointers)."""


def _write_database_open_session_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_database_open_session_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_database_open_session_params_codec = _Codec(0, 0, _write_database_open_session_params, _read_database_open_session_params)
"""Wire codec for ``DatabaseOpenSessionParams`` (0 data words, 0 pointers)."""


def _write_database_open_session_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _adapter_session_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_database_open_session_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _adapter_session_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_database_open_session_results_codec = _Codec(0, 1, _write_database_open_session_results, _read_database_open_session_results)
"""Wire codec for ``DatabaseOpenSessionResults`` (0 data words, 1 pointers)."""


def _write_database_drop_unit_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["unitRef"])


def _read_database_drop_unit_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "unitRef": s.get_text(0),
    }


_database_drop_unit_params_codec = _Codec(0, 1, _write_database_drop_unit_params, _read_database_drop_unit_params)
"""Wire codec for ``DatabaseDropUnitParams`` (0 data words, 1 pointers)."""


def _write_database_drop_unit_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_database_drop_unit_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_database_drop_unit_results_codec = _Codec(0, 1, _write_database_drop_unit_results, _read_database_drop_unit_results)
"""Wire codec for ``DatabaseDropUnitResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_capabilities_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_adapter_database_session_capabilities_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_adapter_database_session_capabilities_params_codec = _Codec(0, 0, _write_adapter_database_session_capabilities_params, _read_adapter_database_session_capabilities_params)
"""Wire codec for ``AdapterDatabaseSessionCapabilitiesParams`` (0 data words, 0 pointers)."""


def _write_adapter_database_session_capabilities_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _db_capabilities_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_capabilities_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _db_capabilities_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_capabilities_results_codec = _Codec(0, 1, _write_adapter_database_session_capabilities_results, _read_adapter_database_session_capabilities_results)
"""Wire codec for ``AdapterDatabaseSessionCapabilitiesResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_execute_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _adapter_execute_request_codec.write(s.init_struct(0, 2, 7), v["request"], caps)


def _read_adapter_database_session_execute_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _adapter_execute_request_codec.read(s.get_struct(0, 2, 7), caps),
    }


_adapter_database_session_execute_params_codec = _Codec(0, 1, _write_adapter_database_session_execute_params, _read_adapter_database_session_execute_params)
"""Wire codec for ``AdapterDatabaseSessionExecuteParams`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_execute_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _execute_result_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_execute_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _execute_result_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_execute_results_codec = _Codec(0, 1, _write_adapter_database_session_execute_results, _read_adapter_database_session_execute_results)
"""Wire codec for ``AdapterDatabaseSessionExecuteResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_close_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_adapter_database_session_close_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_adapter_database_session_close_params_codec = _Codec(0, 0, _write_adapter_database_session_close_params, _read_adapter_database_session_close_params)
"""Wire codec for ``AdapterDatabaseSessionCloseParams`` (0 data words, 0 pointers)."""


def _write_adapter_database_session_close_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_close_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_close_results_codec = _Codec(0, 1, _write_adapter_database_session_close_results, _read_adapter_database_session_close_results)
"""Wire codec for ``AdapterDatabaseSessionCloseResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_bootstrap_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_adapter_database_session_bootstrap_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_adapter_database_session_bootstrap_params_codec = _Codec(0, 0, _write_adapter_database_session_bootstrap_params, _read_adapter_database_session_bootstrap_params)
"""Wire codec for ``AdapterDatabaseSessionBootstrapParams`` (0 data words, 0 pointers)."""


def _write_adapter_database_session_bootstrap_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _db_bootstrap_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_bootstrap_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _db_bootstrap_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_bootstrap_results_codec = _Codec(0, 1, _write_adapter_database_session_bootstrap_results, _read_adapter_database_session_bootstrap_results)
"""Wire codec for ``AdapterDatabaseSessionBootstrapResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_export_identity_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_adapter_database_session_export_identity_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_adapter_database_session_export_identity_params_codec = _Codec(0, 0, _write_adapter_database_session_export_identity_params, _read_adapter_database_session_export_identity_params)
"""Wire codec for ``AdapterDatabaseSessionExportIdentityParams`` (0 data words, 0 pointers)."""


def _write_adapter_database_session_export_identity_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _identity_export_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_export_identity_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _identity_export_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_export_identity_results_codec = _Codec(0, 1, _write_adapter_database_session_export_identity_results, _read_adapter_database_session_export_identity_results)
"""Wire codec for ``AdapterDatabaseSessionExportIdentityResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_import_identity_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    items = s.init_struct_list(0, len(v["rows"]), 1, 1)
    for item, elem in zip(items, v["rows"], strict=True):
        _identity_high_water_codec.write(item, elem, caps)


def _read_adapter_database_session_import_identity_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "rows": [_identity_high_water_codec.read(item, caps) for item in s.get_struct_list(0, 1, 1)],
    }


_adapter_database_session_import_identity_params_codec = _Codec(0, 1, _write_adapter_database_session_import_identity_params, _read_adapter_database_session_import_identity_params)
"""Wire codec for ``AdapterDatabaseSessionImportIdentityParams`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_import_identity_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_import_identity_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_import_identity_results_codec = _Codec(0, 1, _write_adapter_database_session_import_identity_results, _read_adapter_database_session_import_identity_results)
"""Wire codec for ``AdapterDatabaseSessionImportIdentityResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_list_user_relations_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_adapter_database_session_list_user_relations_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_adapter_database_session_list_user_relations_params_codec = _Codec(0, 0, _write_adapter_database_session_list_user_relations_params, _read_adapter_database_session_list_user_relations_params)
"""Wire codec for ``AdapterDatabaseSessionListUserRelationsParams`` (0 data words, 0 pointers)."""


def _write_adapter_database_session_list_user_relations_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _user_relations_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_list_user_relations_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _user_relations_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_list_user_relations_results_codec = _Codec(0, 1, _write_adapter_database_session_list_user_relations_results, _read_adapter_database_session_list_user_relations_results)
"""Wire codec for ``AdapterDatabaseSessionListUserRelationsResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_prepare_unit_restore_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_adapter_database_session_prepare_unit_restore_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_adapter_database_session_prepare_unit_restore_params_codec = _Codec(0, 0, _write_adapter_database_session_prepare_unit_restore_params, _read_adapter_database_session_prepare_unit_restore_params)
"""Wire codec for ``AdapterDatabaseSessionPrepareUnitRestoreParams`` (0 data words, 0 pointers)."""


def _write_adapter_database_session_prepare_unit_restore_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_prepare_unit_restore_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_prepare_unit_restore_results_codec = _Codec(0, 1, _write_adapter_database_session_prepare_unit_restore_results, _read_adapter_database_session_prepare_unit_restore_results)
"""Wire codec for ``AdapterDatabaseSessionPrepareUnitRestoreResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_drop_user_relations_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["names"])


def _read_adapter_database_session_drop_user_relations_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "names": s.get_text_list(0),
    }


_adapter_database_session_drop_user_relations_params_codec = _Codec(0, 1, _write_adapter_database_session_drop_user_relations_params, _read_adapter_database_session_drop_user_relations_params)
"""Wire codec for ``AdapterDatabaseSessionDropUserRelationsParams`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_drop_user_relations_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_drop_user_relations_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_drop_user_relations_results_codec = _Codec(0, 1, _write_adapter_database_session_drop_user_relations_results, _read_adapter_database_session_drop_user_relations_results)
"""Wire codec for ``AdapterDatabaseSessionDropUserRelationsResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_assert_restore_constraints_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_adapter_database_session_assert_restore_constraints_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_adapter_database_session_assert_restore_constraints_params_codec = _Codec(0, 0, _write_adapter_database_session_assert_restore_constraints_params, _read_adapter_database_session_assert_restore_constraints_params)
"""Wire codec for ``AdapterDatabaseSessionAssertRestoreConstraintsParams`` (0 data words, 0 pointers)."""


def _write_adapter_database_session_assert_restore_constraints_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_assert_restore_constraints_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_assert_restore_constraints_results_codec = _Codec(0, 1, _write_adapter_database_session_assert_restore_constraints_results, _read_adapter_database_session_assert_restore_constraints_results)
"""Wire codec for ``AdapterDatabaseSessionAssertRestoreConstraintsResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_execute_streamed_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _adapter_execute_request_codec.write(s.init_struct(0, 2, 7), v["request"], caps)


def _read_adapter_database_session_execute_streamed_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _adapter_execute_request_codec.read(s.get_struct(0, 2, 7), caps),
    }


_adapter_database_session_execute_streamed_params_codec = _Codec(0, 1, _write_adapter_database_session_execute_streamed_params, _read_adapter_database_session_execute_streamed_params)
"""Wire codec for ``AdapterDatabaseSessionExecuteStreamedParams`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_execute_streamed_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _execute_stream_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_execute_streamed_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _execute_stream_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_execute_streamed_results_codec = _Codec(0, 1, _write_adapter_database_session_execute_streamed_results, _read_adapter_database_session_execute_streamed_results)
"""Wire codec for ``AdapterDatabaseSessionExecuteStreamedResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_open_read_view_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_adapter_database_session_open_read_view_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_adapter_database_session_open_read_view_params_codec = _Codec(0, 0, _write_adapter_database_session_open_read_view_params, _read_adapter_database_session_open_read_view_params)
"""Wire codec for ``AdapterDatabaseSessionOpenReadViewParams`` (0 data words, 0 pointers)."""


def _write_adapter_database_session_open_read_view_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _db_unit_handle_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_open_read_view_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _db_unit_handle_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_open_read_view_results_codec = _Codec(0, 1, _write_adapter_database_session_open_read_view_results, _read_adapter_database_session_open_read_view_results)
"""Wire codec for ``AdapterDatabaseSessionOpenReadViewResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_open_staged_unit_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_adapter_database_session_open_staged_unit_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_adapter_database_session_open_staged_unit_params_codec = _Codec(0, 0, _write_adapter_database_session_open_staged_unit_params, _read_adapter_database_session_open_staged_unit_params)
"""Wire codec for ``AdapterDatabaseSessionOpenStagedUnitParams`` (0 data words, 0 pointers)."""


def _write_adapter_database_session_open_staged_unit_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _db_unit_handle_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_open_staged_unit_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _db_unit_handle_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_open_staged_unit_results_codec = _Codec(0, 1, _write_adapter_database_session_open_staged_unit_results, _read_adapter_database_session_open_staged_unit_results)
"""Wire codec for ``AdapterDatabaseSessionOpenStagedUnitResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_execute_on_handle_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["handle"])
    if v.get("request") is not None:
        _adapter_execute_request_codec.write(s.init_struct(1, 2, 7), v["request"], caps)


def _read_adapter_database_session_execute_on_handle_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "handle": s.get_text(0),
        "request": _adapter_execute_request_codec.read(s.get_struct(1, 2, 7), caps),
    }


_adapter_database_session_execute_on_handle_params_codec = _Codec(0, 2, _write_adapter_database_session_execute_on_handle_params, _read_adapter_database_session_execute_on_handle_params)
"""Wire codec for ``AdapterDatabaseSessionExecuteOnHandleParams`` (0 data words, 2 pointers)."""


def _write_adapter_database_session_execute_on_handle_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _execute_result_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_execute_on_handle_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _execute_result_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_execute_on_handle_results_codec = _Codec(0, 1, _write_adapter_database_session_execute_on_handle_results, _read_adapter_database_session_execute_on_handle_results)
"""Wire codec for ``AdapterDatabaseSessionExecuteOnHandleResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_export_handle_identity_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["handle"])


def _read_adapter_database_session_export_handle_identity_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "handle": s.get_text(0),
    }


_adapter_database_session_export_handle_identity_params_codec = _Codec(0, 1, _write_adapter_database_session_export_handle_identity_params, _read_adapter_database_session_export_handle_identity_params)
"""Wire codec for ``AdapterDatabaseSessionExportHandleIdentityParams`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_export_handle_identity_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _identity_export_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_export_handle_identity_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _identity_export_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_export_handle_identity_results_codec = _Codec(0, 1, _write_adapter_database_session_export_handle_identity_results, _read_adapter_database_session_export_handle_identity_results)
"""Wire codec for ``AdapterDatabaseSessionExportHandleIdentityResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_import_handle_identity_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["handle"])
    items = s.init_struct_list(1, len(v["rows"]), 1, 1)
    for item, elem in zip(items, v["rows"], strict=True):
        _identity_high_water_codec.write(item, elem, caps)


def _read_adapter_database_session_import_handle_identity_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "handle": s.get_text(0),
        "rows": [_identity_high_water_codec.read(item, caps) for item in s.get_struct_list(1, 1, 1)],
    }


_adapter_database_session_import_handle_identity_params_codec = _Codec(0, 2, _write_adapter_database_session_import_handle_identity_params, _read_adapter_database_session_import_handle_identity_params)
"""Wire codec for ``AdapterDatabaseSessionImportHandleIdentityParams`` (0 data words, 2 pointers)."""


def _write_adapter_database_session_import_handle_identity_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_import_handle_identity_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_import_handle_identity_results_codec = _Codec(0, 1, _write_adapter_database_session_import_handle_identity_results, _read_adapter_database_session_import_handle_identity_results)
"""Wire codec for ``AdapterDatabaseSessionImportHandleIdentityResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_assert_handle_constraints_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["handle"])


def _read_adapter_database_session_assert_handle_constraints_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "handle": s.get_text(0),
    }


_adapter_database_session_assert_handle_constraints_params_codec = _Codec(0, 1, _write_adapter_database_session_assert_handle_constraints_params, _read_adapter_database_session_assert_handle_constraints_params)
"""Wire codec for ``AdapterDatabaseSessionAssertHandleConstraintsParams`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_assert_handle_constraints_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_assert_handle_constraints_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_assert_handle_constraints_results_codec = _Codec(0, 1, _write_adapter_database_session_assert_handle_constraints_results, _read_adapter_database_session_assert_handle_constraints_results)
"""Wire codec for ``AdapterDatabaseSessionAssertHandleConstraintsResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_commit_staged_unit_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["handle"])


def _read_adapter_database_session_commit_staged_unit_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "handle": s.get_text(0),
    }


_adapter_database_session_commit_staged_unit_params_codec = _Codec(0, 1, _write_adapter_database_session_commit_staged_unit_params, _read_adapter_database_session_commit_staged_unit_params)
"""Wire codec for ``AdapterDatabaseSessionCommitStagedUnitParams`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_commit_staged_unit_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _staged_unit_commit_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_commit_staged_unit_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _staged_unit_commit_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_commit_staged_unit_results_codec = _Codec(0, 1, _write_adapter_database_session_commit_staged_unit_results, _read_adapter_database_session_commit_staged_unit_results)
"""Wire codec for ``AdapterDatabaseSessionCommitStagedUnitResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_close_handle_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["handle"])


def _read_adapter_database_session_close_handle_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "handle": s.get_text(0),
    }


_adapter_database_session_close_handle_params_codec = _Codec(0, 1, _write_adapter_database_session_close_handle_params, _read_adapter_database_session_close_handle_params)
"""Wire codec for ``AdapterDatabaseSessionCloseHandleParams`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_close_handle_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_close_handle_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_close_handle_results_codec = _Codec(0, 1, _write_adapter_database_session_close_handle_results, _read_adapter_database_session_close_handle_results)
"""Wire codec for ``AdapterDatabaseSessionCloseHandleResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_subscribe_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text_list(0, v["channels"])


def _read_adapter_database_session_subscribe_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "channels": s.get_text_list(0),
    }


_adapter_database_session_subscribe_params_codec = _Codec(0, 1, _write_adapter_database_session_subscribe_params, _read_adapter_database_session_subscribe_params)
"""Wire codec for ``AdapterDatabaseSessionSubscribeParams`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_subscribe_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _db_subscription_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_subscribe_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _db_subscription_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_subscribe_results_codec = _Codec(0, 1, _write_adapter_database_session_subscribe_results, _read_adapter_database_session_subscribe_results)
"""Wire codec for ``AdapterDatabaseSessionSubscribeResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_await_notifications_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["subscription"])
    s.set_u32(0, v["waitMs"])


def _read_adapter_database_session_await_notifications_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "subscription": s.get_text(0),
        "waitMs": s.get_u32(0),
    }


_adapter_database_session_await_notifications_params_codec = _Codec(1, 1, _write_adapter_database_session_await_notifications_params, _read_adapter_database_session_await_notifications_params)
"""Wire codec for ``AdapterDatabaseSessionAwaitNotificationsParams`` (1 data words, 1 pointers)."""


def _write_adapter_database_session_await_notifications_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _db_notifications_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_await_notifications_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _db_notifications_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_await_notifications_results_codec = _Codec(0, 1, _write_adapter_database_session_await_notifications_results, _read_adapter_database_session_await_notifications_results)
"""Wire codec for ``AdapterDatabaseSessionAwaitNotificationsResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_unsubscribe_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["subscription"])


def _read_adapter_database_session_unsubscribe_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "subscription": s.get_text(0),
    }


_adapter_database_session_unsubscribe_params_codec = _Codec(0, 1, _write_adapter_database_session_unsubscribe_params, _read_adapter_database_session_unsubscribe_params)
"""Wire codec for ``AdapterDatabaseSessionUnsubscribeParams`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_unsubscribe_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_unsubscribe_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_unsubscribe_results_codec = _Codec(0, 1, _write_adapter_database_session_unsubscribe_results, _read_adapter_database_session_unsubscribe_results)
"""Wire codec for ``AdapterDatabaseSessionUnsubscribeResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_open_snapshot_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["lifetimeMillis"])


def _read_adapter_database_session_open_snapshot_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "lifetimeMillis": s.get_u32(0),
    }


_adapter_database_session_open_snapshot_params_codec = _Codec(1, 0, _write_adapter_database_session_open_snapshot_params, _read_adapter_database_session_open_snapshot_params)
"""Wire codec for ``AdapterDatabaseSessionOpenSnapshotParams`` (1 data words, 0 pointers)."""


def _write_adapter_database_session_open_snapshot_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _db_unit_handle_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_open_snapshot_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _db_unit_handle_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_open_snapshot_results_codec = _Codec(0, 1, _write_adapter_database_session_open_snapshot_results, _read_adapter_database_session_open_snapshot_results)
"""Wire codec for ``AdapterDatabaseSessionOpenSnapshotResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_begin_transaction_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_u32(0, v["lifetimeMillis"])
    s.set_text(0, v["label"])


def _read_adapter_database_session_begin_transaction_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "lifetimeMillis": s.get_u32(0),
        "label": s.get_text(0),
    }


_adapter_database_session_begin_transaction_params_codec = _Codec(1, 1, _write_adapter_database_session_begin_transaction_params, _read_adapter_database_session_begin_transaction_params)
"""Wire codec for ``AdapterDatabaseSessionBeginTransactionParams`` (1 data words, 1 pointers)."""


def _write_adapter_database_session_begin_transaction_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _db_unit_handle_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_begin_transaction_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _db_unit_handle_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_begin_transaction_results_codec = _Codec(0, 1, _write_adapter_database_session_begin_transaction_results, _read_adapter_database_session_begin_transaction_results)
"""Wire codec for ``AdapterDatabaseSessionBeginTransactionResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_commit_transaction_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["handle"])


def _read_adapter_database_session_commit_transaction_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "handle": s.get_text(0),
    }


_adapter_database_session_commit_transaction_params_codec = _Codec(0, 1, _write_adapter_database_session_commit_transaction_params, _read_adapter_database_session_commit_transaction_params)
"""Wire codec for ``AdapterDatabaseSessionCommitTransactionParams`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_commit_transaction_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_commit_transaction_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_commit_transaction_results_codec = _Codec(0, 1, _write_adapter_database_session_commit_transaction_results, _read_adapter_database_session_commit_transaction_results)
"""Wire codec for ``AdapterDatabaseSessionCommitTransactionResults`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_rollback_transaction_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["handle"])


def _read_adapter_database_session_rollback_transaction_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "handle": s.get_text(0),
    }


_adapter_database_session_rollback_transaction_params_codec = _Codec(0, 1, _write_adapter_database_session_rollback_transaction_params, _read_adapter_database_session_rollback_transaction_params)
"""Wire codec for ``AdapterDatabaseSessionRollbackTransactionParams`` (0 data words, 1 pointers)."""


def _write_adapter_database_session_rollback_transaction_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_adapter_database_session_rollback_transaction_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_adapter_database_session_rollback_transaction_results_codec = _Codec(0, 1, _write_adapter_database_session_rollback_transaction_results, _read_adapter_database_session_rollback_transaction_results)
"""Wire codec for ``AdapterDatabaseSessionRollbackTransactionResults`` (0 data words, 1 pointers)."""


def _write_guest_database_execute_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _execute_request_codec.write(s.init_struct(0, 1, 3), v["request"], caps)


def _read_guest_database_execute_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _execute_request_codec.read(s.get_struct(0, 1, 3), caps),
    }


_guest_database_execute_params_codec = _Codec(0, 1, _write_guest_database_execute_params, _read_guest_database_execute_params)
"""Wire codec for ``GuestDatabaseExecuteParams`` (0 data words, 1 pointers)."""


def _write_guest_database_execute_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _execute_result_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_guest_database_execute_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _execute_result_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_guest_database_execute_results_codec = _Codec(0, 1, _write_guest_database_execute_results, _read_guest_database_execute_results)
"""Wire codec for ``GuestDatabaseExecuteResults`` (0 data words, 1 pointers)."""


def _write_guest_database_close_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_guest_database_close_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_guest_database_close_params_codec = _Codec(0, 0, _write_guest_database_close_params, _read_guest_database_close_params)
"""Wire codec for ``GuestDatabaseCloseParams`` (0 data words, 0 pointers)."""


def _write_guest_database_close_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_guest_database_close_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_guest_database_close_results_codec = _Codec(0, 1, _write_guest_database_close_results, _read_guest_database_close_results)
"""Wire codec for ``GuestDatabaseCloseResults`` (0 data words, 1 pointers)."""


def _write_guest_database_limits_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_guest_database_limits_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_guest_database_limits_params_codec = _Codec(0, 0, _write_guest_database_limits_params, _read_guest_database_limits_params)
"""Wire codec for ``GuestDatabaseLimitsParams`` (0 data words, 0 pointers)."""


def _write_guest_database_limits_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _db_capabilities_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_guest_database_limits_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _db_capabilities_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_guest_database_limits_results_codec = _Codec(0, 1, _write_guest_database_limits_results, _read_guest_database_limits_results)
"""Wire codec for ``GuestDatabaseLimitsResults`` (0 data words, 1 pointers)."""


def _write_guest_database_execute_streamed_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("request") is not None:
        _execute_request_codec.write(s.init_struct(0, 1, 3), v["request"], caps)


def _read_guest_database_execute_streamed_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "request": _execute_request_codec.read(s.get_struct(0, 1, 3), caps),
    }


_guest_database_execute_streamed_params_codec = _Codec(0, 1, _write_guest_database_execute_streamed_params, _read_guest_database_execute_streamed_params)
"""Wire codec for ``GuestDatabaseExecuteStreamedParams`` (0 data words, 1 pointers)."""


def _write_guest_database_execute_streamed_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _execute_stream_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_guest_database_execute_streamed_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _execute_stream_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_guest_database_execute_streamed_results_codec = _Codec(0, 1, _write_guest_database_execute_streamed_results, _read_guest_database_execute_streamed_results)
"""Wire codec for ``GuestDatabaseExecuteStreamedResults`` (0 data words, 1 pointers)."""


def _write_plugin_worker_describe_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_plugin_worker_describe_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_plugin_worker_describe_params_codec = _Codec(0, 0, _write_plugin_worker_describe_params, _read_plugin_worker_describe_params)
"""Wire codec for ``PluginWorkerDescribeParams`` (0 data words, 0 pointers)."""


def _write_plugin_worker_describe_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _describe_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_plugin_worker_describe_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _describe_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_plugin_worker_describe_results_codec = _Codec(0, 1, _write_plugin_worker_describe_results, _read_plugin_worker_describe_results)
"""Wire codec for ``PluginWorkerDescribeResults`` (0 data words, 1 pointers)."""


def _write_plugin_worker_open_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("invocation") is not None:
        _invocation_codec.write(s.init_struct(0, 2, 4), v["invocation"], caps)
    if v.get("bindings") is not None:
        _bindings_codec.write(s.init_struct(1, 0, 24), v["bindings"], caps)


def _read_plugin_worker_open_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "invocation": _invocation_codec.read(s.get_struct(0, 2, 4), caps),
        "bindings": _bindings_codec.read(s.get_struct(1, 0, 24), caps),
    }


_plugin_worker_open_params_codec = _Codec(0, 2, _write_plugin_worker_open_params, _read_plugin_worker_open_params)
"""Wire codec for ``PluginWorkerOpenParams`` (0 data words, 2 pointers)."""


def _write_plugin_worker_open_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _entrypoints_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_plugin_worker_open_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _entrypoints_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_plugin_worker_open_results_codec = _Codec(0, 1, _write_plugin_worker_open_results, _read_plugin_worker_open_results)
"""Wire codec for ``PluginWorkerOpenResults`` (0 data words, 1 pointers)."""


def _write_plugin_worker_shutdown_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    pass


def _read_plugin_worker_shutdown_params(s: _StructReader, caps: _CapTable) -> Any:
    return {}


_plugin_worker_shutdown_params_codec = _Codec(0, 0, _write_plugin_worker_shutdown_params, _read_plugin_worker_shutdown_params)
"""Wire codec for ``PluginWorkerShutdownParams`` (0 data words, 0 pointers)."""


def _write_plugin_worker_shutdown_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _empty_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_plugin_worker_shutdown_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _empty_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_plugin_worker_shutdown_results_codec = _Codec(0, 1, _write_plugin_worker_shutdown_results, _read_plugin_worker_shutdown_results)
"""Wire codec for ``PluginWorkerShutdownResults`` (0 data words, 1 pointers)."""


def _write_plugin_worker_database_migrations_params(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    s.set_text(0, v["binding"])


def _read_plugin_worker_database_migrations_params(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "binding": s.get_text(0),
    }


_plugin_worker_database_migrations_params_codec = _Codec(0, 1, _write_plugin_worker_database_migrations_params, _read_plugin_worker_database_migrations_params)
"""Wire codec for ``PluginWorkerDatabaseMigrationsParams`` (0 data words, 1 pointers)."""


def _write_plugin_worker_database_migrations_results(s: _CapnpStruct, v: Any, caps: _CapTable) -> None:
    if v.get("result") is not None:
        _plugin_migrations_reply_codec.write(s.init_struct(0, 1, 1), v["result"], caps)


def _read_plugin_worker_database_migrations_results(s: _StructReader, caps: _CapTable) -> Any:
    return {
        "result": _plugin_migrations_reply_codec.read(s.get_struct(0, 1, 1), caps),
    }


_plugin_worker_database_migrations_results_codec = _Codec(0, 1, _write_plugin_worker_database_migrations_results, _read_plugin_worker_database_migrations_results)
"""Wire codec for ``PluginWorkerDatabaseMigrationsResults`` (0 data words, 1 pointers)."""
