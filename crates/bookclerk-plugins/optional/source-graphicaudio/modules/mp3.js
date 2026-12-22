/**
 * The exact length of an MP3 stream, from its first bytes.
 *
 * GraphicAudio lists a running time in whole minutes only. Its encoder
 * writes an info header into the first frame that counts every frame of the
 * file, so a few kilobytes give the length to within a frame or two.
 *
 * The readers are sans-IO: they take bytes and are what the
 * `graphicaudio_mp3` fuzz target drives. They never estimate from the
 * bitrate: a file without a frame count has no exact length here.
 */
/** Bytes of an ID3v2 header (and of its footer), which hold the tag's size. */
export const ID3_HEADER_BYTES = 10;
/**
 * Bytes to read at the end of the tag: the frame header, the side
 * information (at most 32 bytes) and the info header's frame count.
 */
export const FRAME_HEAD_BYTES = 64;
/** Sample rates of MPEG 1 by header index; MPEG 2 halves and 2.5 quarters them. */
const MPEG1_SAMPLE_RATES = [44_100, 48_000, 32_000];
/**
 * How many bytes an ID3v2 tag at the start of a file takes.
 *
 * @param head - The file's first {@link ID3_HEADER_BYTES} bytes or more.
 * @returns The tag's bytes with its header and footer, 0 when the file does
 *   not start with a tag, or `undefined` when the tag's size is malformed or
 *   cut off.
 */
export function id3TagBytes(head) {
    if (head[0] !== 0x49 || head[1] !== 0x44 || head[2] !== 0x33)
        return 0;
    if (head.length < ID3_HEADER_BYTES)
        return undefined;
    let size = 0;
    // Four bytes of seven bits each, highest first.
    for (const byte of head.subarray(6, 10)) {
        if (byte > 0x7f)
            return undefined;
        size = size * 128 + byte;
    }
    const footer = ((head[5] ?? 0) & 0x10) !== 0 ? ID3_HEADER_BYTES : 0;
    return ID3_HEADER_BYTES + size + footer;
}
/**
 * The length of a layer III stream, from the frame count its encoder wrote
 * into the first frame (a `Xing` or `Info` header).
 *
 * @param frame - The bytes at the first frame.
 * @returns The length in whole milliseconds, or `undefined` when the bytes
 *   are not a layer III frame, or carry no frame count or one of zero.
 */
export function mp3DurationMs(frame) {
    const [sync, second, third, fourth] = frame;
    if (sync !== 0xff || second === undefined || third === undefined || fourth === undefined) {
        return undefined;
    }
    if ((second & 0xe0) !== 0xe0)
        return undefined;
    const version = (second >> 3) & 3; // 3: MPEG 1, 2: MPEG 2, 0: MPEG 2.5
    const layer = (second >> 1) & 3; // 1: layer III
    const base = MPEG1_SAMPLE_RATES[(third >> 2) & 3];
    if (version === 1 || layer !== 1 || base === undefined)
        return undefined;
    const mpeg1 = version === 3;
    const sampleRate = base / (mpeg1 ? 1 : version === 2 ? 2 : 4);
    const samplesPerFrame = mpeg1 ? 1152 : 576;
    const mono = fourth >> 6 === 3;
    // The info header follows the frame header and the side information.
    const at = 4 + (mpeg1 ? (mono ? 17 : 32) : mono ? 9 : 17);
    if (frame.length < at + 12)
        return undefined;
    const name = String.fromCharCode(...frame.subarray(at, at + 4));
    if (name !== "Xing" && name !== "Info")
        return undefined;
    const view = new DataView(frame.buffer, frame.byteOffset, frame.byteLength);
    const hasFrameCount = (view.getUint32(at + 4) & 1) !== 0;
    const frames = hasFrameCount ? view.getUint32(at + 8) : 0;
    if (frames === 0)
        return undefined;
    return Math.round((frames * samplesPerFrame * 1000) / sampleRate);
}
