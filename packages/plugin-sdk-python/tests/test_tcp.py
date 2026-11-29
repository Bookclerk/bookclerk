"""The SDK's ``connect()`` through the testkit's fake relay, and the frame codec.

The TypeScript SDK runs the same cases (``scripts/test-tcp.mjs``); the frame
layout is the one ``bookclerk-workerd::egress_starttls`` speaks.
"""

from __future__ import annotations

import asyncio
import random
import unittest

from bookclerk_plugin_sdk.tcp import (
    MAX_TCP_FRAME_PAYLOAD,
    STARTTLS_HOST_SUFFIX,
    RelayFrame,
    RelayFrameDecoder,
    connect,
    encode_data_frames,
    encode_start_tls_frame,
    parse_tcp_address,
)
from bookclerk_plugin_sdk.testkit import TestConnect, TestTcpConnection


async def read_until(sock, suffix: str) -> str:
    out = ""
    while not out.endswith(suffix):
        chunk = await sock.read()
        if chunk is None:
            raise AssertionError(f"closed after {out!r}")
        out += chunk.decode()
    return out


def smtp(case: unittest.TestCase):
    async def serve(conn: TestTcpConnection) -> None:
        await conn.write("220 mail ready\r\n")
        case.assertEqual(await conn.read_line(), "EHLO test\r\n")
        await conn.write("250-mail\r\n250 STARTTLS\r\n")
        case.assertEqual(await conn.read_line(), "STARTTLS\r\n")
        case.assertFalse(conn.tls)
        await conn.write("220 go ahead\r\n")
        await conn.wait_for_tls()
        if not conn.tls:
            return
        case.assertEqual(await conn.read_line(), "EHLO test\r\n")
        await conn.write("250 secure\r\n")

    return serve


async def to_go_ahead(sock) -> None:
    await read_until(sock, "\r\n")
    await sock.write(b"EHLO test\r\n")
    await read_until(sock, "STARTTLS\r\n")
    await sock.write(b"STARTTLS\r\n")
    assert await read_until(sock, "\r\n") == "220 go ahead\r\n"


class ConnectTest(unittest.IsolatedAsyncioTestCase):
    async def test_starttls_upgrades_and_carries_plaintext(self) -> None:
        fake = TestConnect(smtp(self))
        plain = await fake.connect(("mail.example.com", 587), secure_transport="starttls")
        self.assertEqual(await read_until(plain, "\r\n"), "220 mail ready\r\n")
        await plain.write(b"EHLO test\r\n")
        self.assertIn("250 STARTTLS", await read_until(plain, "STARTTLS\r\n"))
        await plain.write(b"STARTTLS\r\n")
        self.assertEqual(await read_until(plain, "\r\n"), "220 go ahead\r\n")
        secure = await plain.start_tls()
        self.assertTrue(secure.tls)
        await secure.write(b"EHLO test\r\n")
        self.assertEqual(await read_until(secure, "\r\n"), "250 secure\r\n")
        self.assertEqual(
            [(d.hostname, d.port, d.tunnel) for d in fake.dials],
            [("mail.example.com", 587, "framed")],
        )
        with self.assertRaises(RuntimeError):
            await plain.start_tls()
        with self.assertRaises(RuntimeError):
            await secure.start_tls()
        with self.assertRaises(RuntimeError):
            await plain.write(b"x")
        await secure.close()

    async def test_on_upgrades_before_the_first_byte(self) -> None:
        async def serve(conn: TestTcpConnection) -> None:
            await conn.wait_for_tls()
            self.assertTrue(conn.tls)
            self.assertEqual(await conn.read_line(), "PING\n")
            await conn.write("PONG\n")

        fake = TestConnect(serve)
        sock = await fake.connect("db.example.com:5432", secure_transport="on")
        self.assertTrue(sock.tls)
        await sock.write(b"PING\n")
        self.assertEqual(await read_until(sock, "\n"), "PONG\n")
        with self.assertRaises(RuntimeError):
            await sock.start_tls()

    async def test_a_failed_handshake_raises_with_the_reason(self) -> None:
        fake = TestConnect(
            smtp(self), tls_failure=lambda _host: "invalid peer certificate: NotValidForName"
        )
        plain = await fake.connect(("mail.example.com", 587), secure_transport="starttls")
        await to_go_ahead(plain)
        with self.assertRaisesRegex(
            ConnectionError, "TLS handshake failed: invalid peer certificate"
        ):
            await plain.start_tls()

    async def test_a_refused_grant_raises_network_not_granted(self) -> None:
        fake = TestConnect(smtp(self), allows=lambda _h, _p: False)
        with self.assertRaisesRegex(ConnectionError, "network_not_granted"):
            await fake.connect(("mail.example.com", 25), secure_transport="starttls")

    async def test_a_plain_socket_is_not_framed(self) -> None:
        async def serve(conn: TestTcpConnection) -> None:
            got = await conn.read()
            assert got is not None
            await conn.write(got)

        fake = TestConnect(serve)
        sock = await connect(("echo.example.com", 7), dial=fake.dial)
        await sock.write(b"raw")
        self.assertEqual(await read_until(sock, "raw"), "raw")
        self.assertEqual(fake.dials[0].tunnel, "off")
        with self.assertRaises(RuntimeError):
            await sock.start_tls()
        self.assertIsNone(await sock.read())

    async def test_large_writes_split_into_bounded_frames(self) -> None:
        big = bytes(i % 251 for i in range(MAX_TCP_FRAME_PAYLOAD * 3 + 17))
        received = [0]

        async def serve(conn: TestTcpConnection) -> None:
            while received[0] < len(big):
                chunk = await conn.read()
                assert chunk is not None and len(chunk) <= MAX_TCP_FRAME_PAYLOAD
                received[0] += len(chunk)
            await conn.write(big)

        fake = TestConnect(serve)
        sock = await fake.connect(("bulk.example.com", 9000), secure_transport="starttls")
        await sock.write(big)
        back = bytearray()
        while len(back) < len(big):
            chunk = await sock.read()
            assert chunk is not None
            back += chunk
        self.assertEqual(received[0], len(big))
        self.assertEqual(bytes(back), big)

    async def test_bad_addresses_and_ipv6_tls_targets_are_refused_before_dialing(self) -> None:
        dials: list[tuple[str, int]] = []

        async def dial(host: str, port: int):
            dials.append((host, port))
            raise AssertionError("unreachable")

        for address, mode in [
            ("nohost", "off"),
            (("a", 0), "off"),
            (("a", 70000), "off"),
            (("::1", 443), "on"),
            ((f"x{STARTTLS_HOST_SUFFIX}", 1), "on"),
            (("a", 1), "maybe"),
        ]:
            with self.assertRaises(ValueError, msg=repr(address)):
                await connect(address, secure_transport=mode, dial=dial)  # type: ignore[arg-type]
        self.assertEqual(dials, [])
        self.assertEqual(parse_tcp_address("[::1]:25"), ("::1", 25))


class ScriptedRaw:
    """A raw relay socket the test feeds byte by byte."""

    def __init__(self) -> None:
        """An open socket with nothing queued."""
        self.incoming: asyncio.Queue[bytes | None] = asyncio.Queue()
        self.sent = bytearray()
        self.reads = 0
        self.write_closed = False
        self.closed = False

    async def read(self) -> bytes | None:
        """The next queued chunk, or ``None`` once ended."""
        self.reads += 1
        item = await self.incoming.get()
        if item is None:
            self.incoming.put_nowait(None)
        return item

    async def write(self, data: bytes) -> None:
        """Records ``data``."""
        if self.closed or self.write_closed:
            raise ConnectionError("closed")
        self.sent += data

    async def close_write(self) -> None:
        """Records the half-close."""
        self.write_closed = True

    async def close(self) -> None:
        """Records the close and ends reads."""
        self.closed = True
        self.incoming.put_nowait(None)

    def send(self, data: bytes) -> None:
        """Queues relay bytes for the plugin."""
        self.incoming.put_nowait(bytes(data))

    def end(self) -> None:
        """Ends the relay's side."""
        self.incoming.put_nowait(None)


READY = bytes([1, 0, 0])
CLOSED = bytes([3, 0, 0])


async def scripted_go_ahead(greeting: bytes | None = None) -> tuple[ScriptedRaw, object]:
    """A STARTTLS socket on a scripted relay, past the go-ahead."""
    raw = ScriptedRaw()

    async def dial(_host: str, _port: int) -> ScriptedRaw:
        return raw

    sock = await connect(("mail.example.com", 587), secure_transport="starttls", dial=dial)
    raw.send(greeting if greeting is not None else encode_data_frames(b"220 go\r\n"))
    assert await sock.read() == b"220 go\r\n"
    return raw, sock


class TlsBoundaryTest(unittest.IsolatedAsyncioTestCase):
    async def test_plaintext_the_plugin_did_not_read_fails_the_upgrade(self) -> None:
        raw, sock = await scripted_go_ahead(
            encode_data_frames(b"220 go\r\n") + encode_data_frames(b"250 evil\r\n")
        )
        with self.assertRaisesRegex(ValueError, "did not read before TLS"):
            await sock.start_tls()
        self.assertTrue(raw.closed)
        self.assertEqual(bytes(raw.sent), b"", "no start frame went out")

    async def test_data_before_tls_ready_fails_the_upgrade(self) -> None:
        evil = encode_data_frames(b"250 evil\r\n")
        for chunks in ([evil + READY], [evil[:4], evil[4:], READY], [evil[:2], evil[2:], READY]):
            raw, sock = await scripted_go_ahead()
            for chunk in chunks:
                raw.send(chunk)
            with self.assertRaisesRegex(ValueError, "sent data while TLS was starting"):
                await sock.start_tls()
            self.assertTrue(raw.closed)

    async def test_tls_ready_and_the_first_secure_data_in_one_read(self) -> None:
        raw, sock = await scripted_go_ahead()
        raw.send(READY + encode_data_frames(b"250 secure\r\n"))
        secure = await sock.start_tls()
        self.assertEqual(await secure.read(), b"250 secure\r\n")
        self.assertEqual(bytes(raw.sent), encode_start_tls_frame())

    async def test_tls_closed_ends_reads_and_a_cut_session_fails_them(self) -> None:
        for ending, clean in ((CLOSED, True), (b"", False)):
            raw, sock = await scripted_go_ahead()
            raw.send(READY + encode_data_frames(b"250 reply\r\n") + ending)
            raw.end()
            secure = await sock.start_tls()
            self.assertEqual(await secure.read(), b"250 reply\r\n")
            if clean:
                self.assertIsNone(await secure.read())
            else:
                with self.assertRaisesRegex(ConnectionError, "truncated"):
                    await secure.read()

    async def test_the_testkit_server_ends_tls_cleanly_or_cuts(self) -> None:
        for cut in (False, True):

            async def serve(conn: TestTcpConnection, cut: bool = cut) -> None:
                await conn.wait_for_tls()
                await conn.write("bye\n")
                if cut:
                    await conn.cut()

            fake = TestConnect(serve)
            sock = await fake.connect("db.example.com:5432", secure_transport="on")
            self.assertEqual(await sock.read(), b"bye\n")
            if cut:
                with self.assertRaisesRegex(ConnectionError, "truncated"):
                    await sock.read()
            else:
                self.assertIsNone(await sock.read())

    async def test_the_end_before_tls_ready_fails_the_upgrade(self) -> None:
        raw, sock = await scripted_go_ahead()
        raw.end()
        with self.assertRaisesRegex(ConnectionError, "closed before TLS was ready"):
            await sock.start_tls()

    async def test_cancelling_the_handshake_closes_the_connection(self) -> None:
        raw, sock = await scripted_go_ahead()
        task = asyncio.ensure_future(sock.start_tls())
        await asyncio.sleep(0.01)
        task.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await task
        self.assertTrue(raw.closed)

    async def test_a_pending_read_refuses_the_upgrade_without_hanging(self) -> None:
        raw, sock = await scripted_go_ahead()
        pending = asyncio.ensure_future(sock.read())
        await asyncio.sleep(0.01)
        # The peer is silent, waiting for a ClientHello that never comes.
        with self.assertRaisesRegex(RuntimeError, "a read is waiting"):
            await asyncio.wait_for(sock.start_tls(), 1)
        self.assertEqual(bytes(raw.sent), b"", "no start frame went out")
        # The socket stays plain and can still be closed, ending the read.
        await sock.close()
        self.assertTrue(raw.closed)
        self.assertIsNone(await asyncio.wait_for(pending, 1))

    async def test_writes_from_the_stale_socket_are_refused(self) -> None:
        raw, sock = await scripted_go_ahead()
        raw.send(READY)
        upgrade = asyncio.ensure_future(sock.start_tls())
        await asyncio.sleep(0)
        with self.assertRaises(RuntimeError):
            await sock.write(b"leak\r\n")
        secure = await upgrade
        await secure.write(b"EHLO\r\n")
        self.assertEqual(
            bytes(raw.sent), encode_start_tls_frame() + encode_data_frames(b"EHLO\r\n")
        )

    async def test_half_close_and_stale_close(self) -> None:
        raw, sock = await scripted_go_ahead()
        raw.send(READY)
        secure = await sock.start_tls()
        await sock.close()
        await sock.close_write()
        self.assertFalse(raw.closed or raw.write_closed)
        await secure.write(b"QUIT\r\n")
        await secure.close_write()
        self.assertTrue(raw.write_closed)
        with self.assertRaises(RuntimeError):
            await secure.write(b"more")
        raw.send(encode_data_frames(b"221 bye\r\n") + CLOSED)
        self.assertEqual(await secure.read(), b"221 bye\r\n")
        raw.end()
        self.assertIsNone(await secure.read())
        self.assertIsNone(await secure.read())
        await secure.close()
        self.assertTrue(raw.closed)

    async def test_reads_pull_only_on_demand(self) -> None:
        raw, sock = await scripted_go_ahead()
        before = raw.reads
        for i in range(50):
            raw.send(encode_data_frames(bytes([i]) * 1024))
        await asyncio.sleep(0.01)
        self.assertEqual(raw.reads, before, "nothing read without a reader")
        await sock.read()
        self.assertEqual(raw.reads, before + 1)

    async def test_random_relay_answers_follow_the_state_machine(self) -> None:
        rng = random.Random(11)
        for _ in range(300):
            kinds = ["data", "ready", "failed", "closed"]
            events = [rng.choice(kinds) for _ in range(rng.randrange(6))]
            encoded = {"ready": READY, "closed": CLOSED, "failed": bytes([2, 0, 1, 120])}
            stream = b"".join(
                encode_data_frames(f"d{i}".encode()) if kind == "data" else encoded[kind]
                for i, kind in enumerate(events)
            )
            raw, sock = await scripted_go_ahead()
            at = 0
            while at < len(stream):
                n = 1 + rng.randrange(4)
                raw.send(stream[at : at + n])
                at += n
            raw.end()
            first = events[0] if events else None
            if first != "ready":
                expected = {
                    "data": (ValueError, "sent data while TLS"),
                    "failed": (ConnectionError, "TLS handshake failed"),
                    "closed": (ValueError, "tls_closed unasked"),
                    None: (ConnectionError, "closed before TLS"),
                }[first]
                with self.assertRaisesRegex(*expected, msg=repr(events)):
                    await sock.start_tls()
                continue
            secure = await sock.start_tls()
            # After ready: data until TLS closed (a clean end); anything
            # else, or the transport ending first, is an error.
            want, tail_error = [], True
            for i, kind in enumerate(events[1:], start=1):
                if kind == "closed":
                    tail_error = False
                    break
                if kind != "data":
                    break
                want.append(f"d{i}".encode())
            got, errored = [], False
            while True:
                try:
                    chunk = await secure.read()
                except (ValueError, ConnectionError):
                    errored = True
                    break
                if chunk is None:
                    break
                got.append(chunk)
            self.assertEqual(b"".join(got), b"".join(want), repr(events))
            self.assertEqual(errored, tail_error, repr(events))


class FrameCodecTest(unittest.TestCase):
    def test_the_codec_matches_the_relay_layout(self) -> None:
        self.assertEqual(list(encode_start_tls_frame()), [1, 0, 0])
        self.assertEqual(list(encode_data_frames(b"hi")), [0, 0, 2, 104, 105])
        self.assertEqual(encode_data_frames(b""), b"")
        d = RelayFrameDecoder()
        d.push(bytes([0, 0, 2, 104]))
        self.assertIsNone(d.next())
        d.push(bytes([105, 1, 0, 0, 2, 0, 2, 110, 111, 3, 0, 0]))
        self.assertEqual(d.next(), RelayFrame("data", b"hi"))
        self.assertEqual(d.next(), RelayFrame("tls_ready"))
        self.assertEqual(d.next(), RelayFrame("tls_failed", b"no"))
        self.assertEqual(d.next(), RelayFrame("tls_closed"))
        self.assertIsNone(d.next())
        for bad in ([0, 0, 0], [0, 0x40, 0x01], [1, 0, 1], [2, 0x02, 0x01], [3, 0, 1], [4, 0, 0]):
            decoder = RelayFrameDecoder()
            decoder.push(bytes(bad))
            with self.assertRaises(ValueError, msg=repr(bad)):
                decoder.next()

    def test_random_streams_decode_like_an_independent_reading(self) -> None:
        rng = random.Random(7)
        for _ in range(3000):
            data = bytes(
                rng.randrange(256) if rng.randrange(4) == 0 else rng.choice([0, 1, 2, 0, 0, 3, 4])
                for _ in range(rng.randrange(40))
            )
            expected: list[tuple[int, bytes]] = []
            error = False
            at = 0
            while len(data) - at >= 3:
                kind = data[at]
                length = (data[at + 1] << 8) | data[at + 2]
                ok = (
                    (kind == 0 and 1 <= length <= 16384)
                    or (kind == 1 and length == 0)
                    or (kind == 2 and length <= 512)
                    or (kind == 3 and length == 0)
                )
                if not ok:
                    error = True
                    break
                if len(data) - at - 3 < length:
                    break
                expected.append((kind, data[at + 3 : at + 3 + length]))
                at += 3 + length
            decoder = RelayFrameDecoder()
            got: list[tuple[int, bytes]] = []
            threw = False
            step = 1 + rng.randrange(5)
            kinds = {"data": 0, "tls_ready": 1, "tls_failed": 2, "tls_closed": 3}
            for i in range(0, len(data), step):
                decoder.push(data[i : i + step])
                try:
                    while (frame := decoder.next()) is not None:
                        got.append((kinds[frame.kind], frame.payload))
                except ValueError:
                    threw = True
                    break
            self.assertEqual(threw, error, repr(data))
            self.assertEqual(got, expected, repr(data))


if __name__ == "__main__":
    unittest.main()
