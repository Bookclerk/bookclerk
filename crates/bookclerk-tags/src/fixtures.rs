//! Small, valid files for tests, seeds and examples: one tagged M4B, MP3 and
//! FLAC, built in memory. Enabled by the `fixtures` feature; not part of
//! the reader.

// Builders for tests: a value that does not fit is a bug in the fixture.
#![allow(clippy::expect_used)]

use id3::frame::{Chapter, ExtendedText, Picture};
use id3::{Frame, TagLike, Version};

/// FLAC `STREAMINFO` block type.
const STREAMINFO: u8 = 0;
/// FLAC Vorbis comment block type.
const VORBIS_COMMENT: u8 = 4;
/// FLAC picture block type.
const PICTURE: u8 = 6;

/// A box of `kind` around `body`.
///
/// # Panics
///
/// Never: the fixed sizes all fit their fields.
pub fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = (u32::try_from(body.len() + 8).expect("len"))
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

/// A full box (version and flags) of `kind` around `body`.
fn full(kind: &[u8; 4], version: u8, body: &[u8]) -> Vec<u8> {
    let mut inner = vec![version, 0, 0, 0];
    inner.extend_from_slice(body);
    mp4_box(kind, &inner)
}

/// An `ilst` `data` box of well-known type `type_code`.
fn data(type_code: u32, value: &[u8]) -> Vec<u8> {
    let mut body = type_code.to_be_bytes().to_vec();
    body.extend_from_slice(&[0, 0, 0, 0]);
    body.extend_from_slice(value);
    mp4_box(b"data", &body)
}

/// An MPEG-4 `ES_Descriptor` for AAC whose decoder-specific info is `asc`.
fn es_descriptor(asc: &[u8]) -> Vec<u8> {
    let asc_len = u8::try_from(asc.len()).expect("short config");
    assert!(asc_len <= 100, "config too long for the fixture");
    // Object type 0x40 (MPEG-4 audio), stream type audio, buffer size and
    // bit rates left zero, then the config.
    let mut config = vec![0x04, 13 + 2 + asc_len, 0x40, 0x15];
    config.extend_from_slice(&[0u8; 11]);
    config.extend_from_slice(&[0x05, asc_len]);
    config.extend_from_slice(asc);
    let sl = [0x06, 1, 2];
    let mut out = vec![
        0x03,
        3 + u8::try_from(config.len() + sl.len()).expect("len"),
    ];
    out.extend_from_slice(&[0, 1, 0]);
    out.extend_from_slice(&config);
    out.extend_from_slice(&sl);
    out
}

/// A QuickTime chapter title sample.
fn text_sample(title: &str) -> Vec<u8> {
    let mut out = u16::try_from(title.len())
        .expect("len")
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(title.as_bytes());
    out
}

/// An M4B: ftyp, an mdat with fake audio and two chapter samples, then
/// moov with an audio track, a text chapter track, chpl and ilst.
///
/// # Panics
///
/// Never: the fixed sizes all fit their fields.
pub fn tagged_m4b() -> Vec<u8> {
    // AAC-LC, 44.1 kHz, stereo.
    tagged_m4b_with_audio_config(&[0x12, 0x10])
}

/// [`tagged_m4b`] whose `mp4a` sample entry carries `asc` as its MPEG-4
/// `AudioSpecificConfig` (stereo, 44.1 kHz in the entry itself).
///
/// # Panics
///
/// When `asc` is longer than 100 bytes, which a one-byte descriptor length
/// cannot hold here.
pub fn tagged_m4b_with_audio_config(asc: &[u8]) -> Vec<u8> {
    tagged_m4b_with_sample_entry(b"mp4a", &full(b"esds", 0, &es_descriptor(asc)))
}

/// [`tagged_m4b`] whose audio sample entry is of type `kind` (stereo,
/// 44.1 kHz in the entry itself) with `child` as its one child box.
///
/// # Panics
///
/// Never: the fixed sizes all fit their fields.
pub fn tagged_m4b_with_sample_entry(kind: &[u8; 4], child: &[u8]) -> Vec<u8> {
    let ftyp = mp4_box(b"ftyp", b"M4B \0\0\0\0M4B mp42isom");
    let samples = [text_sample("Opening"), text_sample("Chapter One")];
    let mut mdat_body = vec![0xAAu8; 4096];
    let first_sample = u32::try_from(ftyp.len() + 8 + mdat_body.len()).expect("offset");
    for sample in &samples {
        mdat_body.extend_from_slice(sample);
    }
    let mdat = mp4_box(b"mdat", &mdat_body);

    let mut mvhd = vec![0u8; 96];
    mvhd[8..12].copy_from_slice(&1000u32.to_be_bytes());
    mvhd[12..16].copy_from_slice(&90_000u32.to_be_bytes());
    let mvhd = full(b"mvhd", 0, &mvhd);

    let tkhd = |id: u32| {
        let mut body = vec![0u8; 80];
        body[8..12].copy_from_slice(&id.to_be_bytes());
        full(b"tkhd", 0, &body)
    };
    let mdhd = |timescale: u32| {
        let mut body = vec![0u8; 20];
        body[8..12].copy_from_slice(&timescale.to_be_bytes());
        full(b"mdhd", 0, &body)
    };
    let hdlr = |handler: &[u8; 4]| {
        let mut body = vec![0u8; 4];
        body.extend_from_slice(handler);
        body.extend_from_slice(&[0u8; 13]);
        full(b"hdlr", 0, &body)
    };

    // Audio track: an AAC sample description, then a big sample table the
    // reader must skip unread.
    let mut mp4a = vec![0u8; 28];
    // Data reference index, then after version, revision and vendor: two
    // channels, 16-bit samples, and the rate in 16.16.
    mp4a[7] = 1;
    mp4a[16..18].copy_from_slice(&2u16.to_be_bytes());
    mp4a[18..20].copy_from_slice(&16u16.to_be_bytes());
    mp4a[24..28].copy_from_slice(&(44_100u32 << 16).to_be_bytes());
    mp4a.extend_from_slice(child);
    let mut stsd = 1u32.to_be_bytes().to_vec();
    stsd.extend_from_slice(&mp4_box(kind, &mp4a));
    let audio_stbl = mp4_box(
        b"stbl",
        &[
            full(b"stsd", 0, &stsd),
            mp4_box(b"stsz", &vec![0u8; 200_000]),
        ]
        .concat(),
    );
    let audio_minf = mp4_box(b"minf", &audio_stbl);
    let audio_mdia = mp4_box(b"mdia", &[mdhd(44_100), hdlr(b"soun"), audio_minf].concat());
    let tref = mp4_box(b"tref", &mp4_box(b"chap", &2u32.to_be_bytes()));
    let audio = mp4_box(b"trak", &[tkhd(1), tref, audio_mdia].concat());

    // Chapter track: two samples in one chunk, 60 s apart.
    let mut stts = 1u32.to_be_bytes().to_vec();
    stts.extend_from_slice(&2u32.to_be_bytes());
    stts.extend_from_slice(&60_000u32.to_be_bytes());
    let mut stsz = 0u32.to_be_bytes().to_vec();
    stsz.extend_from_slice(&2u32.to_be_bytes());
    for sample in &samples {
        stsz.extend_from_slice(&u32::try_from(sample.len()).expect("len").to_be_bytes());
    }
    let mut stsc = 1u32.to_be_bytes().to_vec();
    stsc.extend_from_slice(&[1u32, 2, 1].map(u32::to_be_bytes).concat());
    let mut stco = 1u32.to_be_bytes().to_vec();
    stco.extend_from_slice(&first_sample.to_be_bytes());
    let text_stbl = mp4_box(
        b"stbl",
        &[
            full(b"stts", 0, &stts),
            full(b"stsz", 0, &stsz),
            full(b"stsc", 0, &stsc),
            full(b"stco", 0, &stco),
        ]
        .concat(),
    );
    let text_mdia = mp4_box(
        b"mdia",
        &[mdhd(1000), hdlr(b"text"), mp4_box(b"minf", &text_stbl)].concat(),
    );
    let text = mp4_box(b"trak", &[tkhd(2), text_mdia].concat());

    let mut chpl = vec![1];
    chpl.extend_from_slice(&0u64.to_be_bytes());
    chpl.push(4);
    chpl.extend_from_slice(b"Nero");
    let chpl = full(b"chpl", 0, &chpl);

    let ilst = mp4_box(
        b"ilst",
        &[
            mp4_box(b"\xA9nam", &data(1, b"The Book")),
            mp4_box(b"\xA9ART", &data(1, b"An Author")),
            mp4_box(b"trkn", &data(0, &[0, 0, 0, 3, 0, 9, 0, 0])),
            mp4_box(
                b"----",
                &[
                    full(b"mean", 0, b"com.pilabor.tone"),
                    full(b"name", 0, b"AUDIBLE_ASIN"),
                    data(1, b"B000000001"),
                ]
                .concat(),
            ),
            mp4_box(b"covr", &data(13, &[0xFF, 0xD8, 0xFF, 0xDB, 9, 9])),
            mp4_box(b"tmpo", &data(21, &[0xFF, 0xFE])),
        ]
        .concat(),
    );
    let meta = full(b"meta", 0, &[hdlr(b"mdir"), ilst].concat());
    let udta = mp4_box(b"udta", &[chpl, meta].concat());
    let moov = mp4_box(b"moov", &[mvhd, audio, text, udta].concat());
    [ftyp, mdat, moov].concat()
}

/// One audio track of [`multitrack_m4b`].
#[derive(Debug, Clone)]
pub struct FixtureTrack {
    /// `tkhd` track id.
    pub id: u32,
    /// Whether `tkhd` marks the track enabled.
    pub enabled: bool,
    /// `tkhd` alternate group.
    pub alt_group: u16,
    /// The three-letter `mdhd` language.
    pub language: [u8; 3],
    /// An `elng` tag, when the track carries one.
    pub extended_language: Option<&'static str>,
    /// A `udta/name`, when the track carries one.
    pub name: Option<&'static str>,
    /// A `udta/kind` MPEG-DASH role value, when the track carries one.
    pub dash_role: Option<&'static str>,
    /// The `tkhd` duration in the movie's 1 kHz timescale.
    pub duration_ms: u32,
    /// The average bitrate a `btrt` box states, when there is one.
    pub btrt_bits: Option<u32>,
}

/// An M4B holding one AAC-LC audio track per entry of `tracks`, in order,
/// with no chapters or tags. The movie lasts as long as the longest track.
///
/// # Panics
///
/// Never: the fixed sizes all fit their fields.
#[must_use]
pub fn multitrack_m4b(tracks: &[FixtureTrack]) -> Vec<u8> {
    multitrack_m4b_with_chapters(tracks, &[])
}

/// [`multitrack_m4b`] where each `(audio track id, chapters)` entry of
/// `chapters` gives that audio track a QuickTime chapter text track of its
/// own (ids from 1001 up, in entry order), named by its `tref/chap`; each
/// chapter is `(title, start ms)`, in order.
///
/// # Panics
///
/// Never: the fixed sizes all fit their fields.
#[must_use]
pub fn multitrack_m4b_with_chapters(
    tracks: &[FixtureTrack],
    chapters: &[(u32, &[(&str, u32)])],
) -> Vec<u8> {
    multitrack_m4b_chapters(tracks, chapters, false)
}

/// [`multitrack_m4b`] where every audio track names one chapter text track
/// (id 1001) holding `chapters`, each `(title, start ms)`, in order.
///
/// # Panics
///
/// Never: the fixed sizes all fit their fields.
#[must_use]
pub fn multitrack_m4b_sharing_chapters(
    tracks: &[FixtureTrack],
    chapters: &[(&str, u32)],
) -> Vec<u8> {
    let first = tracks.first().map_or(1, |track| track.id);
    multitrack_m4b_chapters(tracks, &[(first, chapters)], true)
}

/// The file [`multitrack_m4b_with_chapters`] and
/// [`multitrack_m4b_sharing_chapters`] build; with `shared`, every audio
/// track names the first text track.
fn multitrack_m4b_chapters(
    tracks: &[FixtureTrack],
    chapters: &[(u32, &[(&str, u32)])],
    shared: bool,
) -> Vec<u8> {
    let ftyp = mp4_box(b"ftyp", b"M4B \0\0\0\0M4B mp42isom");
    let mut mdat_body = vec![0xAAu8; 256];
    // Each text track's samples, one chunk each, after the fake audio.
    let mut text_traks = Vec::new();
    let mut text_ids = Vec::new();
    for (at, (audio_id, list)) in chapters.iter().enumerate() {
        let text_id = 1001 + u32::try_from(at).expect("few tracks");
        text_ids.push((*audio_id, text_id));
        let first = u32::try_from(ftyp.len() + 8 + mdat_body.len()).expect("offset");
        let samples: Vec<Vec<u8>> = list.iter().map(|(title, _)| text_sample(title)).collect();
        for sample in &samples {
            mdat_body.extend_from_slice(sample);
        }
        let count = u32::try_from(list.len()).expect("few chapters");
        let mut stts = count.to_be_bytes().to_vec();
        for (index, (_, start)) in list.iter().enumerate() {
            let next = list.get(index + 1).map_or(start + 1000, |(_, next)| *next);
            stts.extend_from_slice(&1u32.to_be_bytes());
            stts.extend_from_slice(&(next - start).to_be_bytes());
        }
        let mut stsz = 0u32.to_be_bytes().to_vec();
        stsz.extend_from_slice(&count.to_be_bytes());
        for sample in &samples {
            stsz.extend_from_slice(&u32::try_from(sample.len()).expect("len").to_be_bytes());
        }
        let mut stsc = 1u32.to_be_bytes().to_vec();
        stsc.extend_from_slice(&[1u32, count, 1].map(u32::to_be_bytes).concat());
        let mut stco = 1u32.to_be_bytes().to_vec();
        stco.extend_from_slice(&first.to_be_bytes());
        let stbl = mp4_box(
            b"stbl",
            &[
                full(b"stts", 0, &stts),
                full(b"stsz", 0, &stsz),
                full(b"stsc", 0, &stsc),
                full(b"stco", 0, &stco),
            ]
            .concat(),
        );
        let mut tkhd = vec![0u8; 80];
        tkhd[8..12].copy_from_slice(&text_id.to_be_bytes());
        let mut mdhd = vec![0u8; 20];
        mdhd[8..12].copy_from_slice(&1000u32.to_be_bytes());
        let mut hdlr = vec![0u8; 4];
        hdlr.extend_from_slice(b"text");
        hdlr.extend_from_slice(&[0u8; 13]);
        let mdia = mp4_box(
            b"mdia",
            &[
                full(b"mdhd", 0, &mdhd),
                full(b"hdlr", 0, &hdlr),
                mp4_box(b"minf", &stbl),
            ]
            .concat(),
        );
        text_traks.push(mp4_box(b"trak", &[full(b"tkhd", 0, &tkhd), mdia].concat()));
    }
    let mdat = mp4_box(b"mdat", &mdat_body);
    let longest = tracks.iter().map(|t| t.duration_ms).max().unwrap_or(0);
    let mut mvhd = vec![0u8; 96];
    mvhd[8..12].copy_from_slice(&1000u32.to_be_bytes());
    mvhd[12..16].copy_from_slice(&longest.to_be_bytes());
    let mut moov = full(b"mvhd", 0, &mvhd);
    for track in tracks {
        let mut tkhd = vec![0u8; 80];
        tkhd[8..12].copy_from_slice(&track.id.to_be_bytes());
        tkhd[16..20].copy_from_slice(&track.duration_ms.to_be_bytes());
        tkhd[30..32].copy_from_slice(&track.alt_group.to_be_bytes());
        let flags = if track.enabled { 0x0F } else { 0x0E };
        let mut tkhd_box = full(b"tkhd", 0, &tkhd);
        tkhd_box[11] = flags;

        let mut mdhd = vec![0u8; 20];
        mdhd[8..12].copy_from_slice(&44_100u32.to_be_bytes());
        let packed = track
            .language
            .iter()
            .fold(0u16, |acc, letter| (acc << 5) | (u16::from(*letter) - 0x60));
        mdhd[16..18].copy_from_slice(&packed.to_be_bytes());
        let mut mdia = full(b"mdhd", 0, &mdhd);
        if let Some(tag) = track.extended_language {
            let mut body = tag.as_bytes().to_vec();
            body.push(0);
            mdia.extend(full(b"elng", 0, &body));
        }
        let mut hdlr = vec![0u8; 4];
        hdlr.extend_from_slice(b"soun");
        hdlr.extend_from_slice(&[0u8; 13]);
        mdia.extend(full(b"hdlr", 0, &hdlr));

        let mut mp4a = vec![0u8; 28];
        mp4a[7] = 1;
        mp4a[16..18].copy_from_slice(&2u16.to_be_bytes());
        mp4a[18..20].copy_from_slice(&16u16.to_be_bytes());
        mp4a[24..28].copy_from_slice(&(44_100u32 << 16).to_be_bytes());
        mp4a.extend(full(b"esds", 0, &es_descriptor(&[0x12, 0x10])));
        if let Some(bits) = track.btrt_bits {
            let mut btrt = vec![0u8; 8];
            btrt.extend_from_slice(&bits.to_be_bytes());
            mp4a.extend(mp4_box(b"btrt", &btrt));
        }
        let mut stsd = 1u32.to_be_bytes().to_vec();
        stsd.extend_from_slice(&mp4_box(b"mp4a", &mp4a));
        let stbl = mp4_box(b"stbl", &full(b"stsd", 0, &stsd));
        mdia.extend(mp4_box(b"minf", &stbl));

        let mut udta = Vec::new();
        if let Some(name) = track.name {
            udta.extend(mp4_box(b"name", name.as_bytes()));
        }
        if let Some(role) = track.dash_role {
            let mut body = b"urn:mpeg:dash:role:2011\0".to_vec();
            body.extend_from_slice(role.as_bytes());
            body.push(0);
            udta.extend(full(b"kind", 0, &body));
        }
        let mut trak = tkhd_box;
        let named = if shared {
            text_ids.first()
        } else {
            text_ids.iter().find(|(audio, _)| *audio == track.id)
        };
        if let Some((_, text_id)) = named {
            trak.extend(mp4_box(b"tref", &mp4_box(b"chap", &text_id.to_be_bytes())));
        }
        trak.extend(mp4_box(b"mdia", &mdia));
        if !udta.is_empty() {
            trak.extend(mp4_box(b"udta", &udta));
        }
        moov.extend(mp4_box(b"trak", &trak));
    }
    for text in text_traks {
        moov.extend(text);
    }
    [ftyp, mdat, mp4_box(b"moov", &moov)].concat()
}

/// A tagged MP3: an ID3v2.4 tag and a few silent frames.
///
/// # Panics
///
/// Never: the fixed tag always encodes.
pub fn tagged_mp3() -> Vec<u8> {
    let mut tag = id3::Tag::new();
    tag.set_title("The Book");
    tag.set_artist("An Author");
    tag.set_album("The Book");
    tag.add_frame(Frame::text("TCOM", "A Narrator"));
    tag.add_frame(Frame::text("TCON", "Fantasy\0Epic"));
    tag.add_frame(ExtendedText {
        description: "ASIN".into(),
        value: "B000000001".into(),
    });
    tag.add_frame(Picture {
        mime_type: "image/jpeg".into(),
        picture_type: id3::frame::PictureType::CoverFront,
        description: String::new(),
        data: vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 4],
    });
    for (i, (title, start)) in [("Opening", 0u32), ("One", 1500)].iter().enumerate() {
        tag.add_frame(Chapter {
            element_id: format!("ch{i}"),
            start_time: *start,
            end_time: start + 1500,
            start_offset: u32::MAX,
            end_offset: u32::MAX,
            frames: vec![Frame::text("TIT2", *title)],
        });
    }
    let mut out = Vec::new();
    tag.write_to(&mut out, Version::Id3v24).expect("write tag");
    let header = [0xFF, 0xFB, 0x90, 0x00];
    for _ in 0..8 {
        let mut frame = vec![0u8; 417];
        frame[..4].copy_from_slice(&header);
        out.extend(frame);
    }
    out
}

/// A FLAC metadata block.
fn block(kind: u8, last: bool, body: &[u8]) -> Vec<u8> {
    let len = u32::try_from(body.len()).expect("len").to_be_bytes();
    let mut out = vec![kind | if last { 0x80 } else { 0 }, len[1], len[2], len[3]];
    out.extend_from_slice(body);
    out
}

/// A Vorbis comment block body (vendor `vendor`) holding `items`.
///
/// # Panics
///
/// When an item is longer than `u32::MAX` bytes.
#[must_use]
pub fn vorbis_comments(items: &[&str]) -> Vec<u8> {
    comments(items)
}

/// The body of [`vorbis_comments`].
fn comments(items: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    let push = |out: &mut Vec<u8>, s: &[u8]| {
        out.extend_from_slice(&u32::try_from(s.len()).expect("len").to_le_bytes());
        out.extend_from_slice(s);
    };
    push(&mut out, b"vendor");
    out.extend_from_slice(&u32::try_from(items.len()).expect("len").to_le_bytes());
    for item in items {
        push(&mut out, item.as_bytes());
    }
    out
}

/// A FLAC file: 10 s at 44.1 kHz, three comments, two chapters, a cover.
///
/// # Panics
///
/// Never: the fixed sizes all fit their fields.
pub fn tagged_flac() -> Vec<u8> {
    let mut streaminfo = vec![0u8; 34];
    let packed: u64 = (44_100u64 << 44) | (1u64 << 41) | (15u64 << 36) | 441_000;
    streaminfo[10..18].copy_from_slice(&packed.to_be_bytes());
    let mut pic = Vec::new();
    pic.extend_from_slice(&3u32.to_be_bytes());
    pic.extend_from_slice(&9u32.to_be_bytes());
    pic.extend_from_slice(b"image/png");
    pic.extend_from_slice(&0u32.to_be_bytes());
    pic.extend_from_slice(&[0u8; 16]);
    let png = b"\x89PNG\r\n\x1a\nrest";
    pic.extend_from_slice(&u32::try_from(png.len()).expect("len").to_be_bytes());
    pic.extend_from_slice(png);
    let mut file = b"fLaC".to_vec();
    file.extend(block(STREAMINFO, false, &streaminfo));
    file.extend(block(1, false, &[0u8; 64]));
    file.extend(block(
        VORBIS_COMMENT,
        false,
        &comments(&[
            "TITLE=The Book",
            "artist=An Author",
            "NARRATOR=Someone",
            "CHAPTER002=00:01:00.5",
            "CHAPTER001=00:00:00.000",
            "CHAPTER001NAME=Start",
            "CHAPTER002NAME=Later",
            "no equals sign",
        ]),
    ));
    file.extend(block(PICTURE, true, &pic));
    file.extend_from_slice(&[0xFF, 0xF8, 0, 0, 0, 0]);
    file
}

/// One Ogg page of stream `serial` with header flags `flags` and granule
/// position `granule`, holding `packets` laced in order. A packet whose
/// length is a multiple of 255 ends with a zero lacing value unless it is
/// the page's last and exactly fills the table (so it continues).
///
/// # Panics
///
/// When the packets need more than 255 lacing values.
#[must_use]
pub fn ogg_page(flags: u8, granule: u64, serial: u32, packets: &[&[u8]]) -> Vec<u8> {
    let mut lacing = Vec::new();
    for (index, packet) in packets.iter().enumerate() {
        let full = packet.len() / 255;
        lacing.extend(std::iter::repeat_n(255u8, full));
        let last = index + 1 == packets.len();
        let fills = last && packet.len() % 255 == 0 && lacing.len() == 255;
        if !fills {
            lacing.push(u8::try_from(packet.len() % 255).expect("remainder"));
        }
    }
    let mut page = b"OggS\0".to_vec();
    page.push(flags);
    page.extend_from_slice(&granule.to_le_bytes());
    page.extend_from_slice(&serial.to_le_bytes());
    page.extend_from_slice(&0u32.to_le_bytes());
    page.extend_from_slice(&0u32.to_le_bytes());
    page.push(u8::try_from(lacing.len()).expect("at most 255 lacing values"));
    page.extend_from_slice(&lacing);
    for packet in packets {
        page.extend_from_slice(packet);
    }
    let crc = crate::ogg::page_crc(&page[..22], &page[26..]);
    page[22..26].copy_from_slice(&crc.to_le_bytes());
    page
}

/// Standard base64 with padding.
fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                let index = usize::try_from((n >> (18 - 6 * i)) & 63).expect("six bits");
                out.push(char::from(DIGITS[index]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// An Ogg Opus file: 10 s of (silent, empty) audio past a 312-sample
/// pre-skip, a title, two chapters and a PNG cover as a
/// `METADATA_BLOCK_PICTURE` comment.
///
/// # Panics
///
/// Never: the fixed sizes all fit their fields.
#[must_use]
pub fn tagged_ogg_opus() -> Vec<u8> {
    let mut head = b"OpusHead".to_vec();
    head.extend_from_slice(&[1, 2]);
    head.extend_from_slice(&312u16.to_le_bytes());
    head.extend_from_slice(&48_000u32.to_le_bytes());
    head.extend_from_slice(&0i16.to_le_bytes());
    head.push(0);
    let mut pic = Vec::new();
    pic.extend_from_slice(&3u32.to_be_bytes());
    pic.extend_from_slice(&9u32.to_be_bytes());
    pic.extend_from_slice(b"image/png");
    pic.extend_from_slice(&0u32.to_be_bytes());
    pic.extend_from_slice(&[0u8; 16]);
    let png = b"\x89PNG\r\n\x1a\nrest";
    pic.extend_from_slice(&u32::try_from(png.len()).expect("len").to_be_bytes());
    pic.extend_from_slice(png);
    let picture = format!("METADATA_BLOCK_PICTURE={}", base64(&pic));
    let mut tags = b"OpusTags".to_vec();
    tags.extend(comments(&[
        "TITLE=The Book",
        "ARTIST=An Author",
        "CHAPTER001=00:00:00.000",
        "CHAPTER001NAME=Start",
        "CHAPTER002=00:00:05.000",
        "CHAPTER002NAME=Later",
        &picture,
    ]));
    let mut file = ogg_page(0x02, 0, 0x4243_4C4B, &[&head]);
    file.extend(ogg_page(0, 0, 0x4243_4C4B, &[&tags]));
    // One silent packet (TOC byte only) on the last page.
    file.extend(ogg_page(0x04, 312 + 480_000, 0x4243_4C4B, &[&[0xF8]]));
    file
}

/// An Ogg file multiplexing two Opus streams, English then German (each
/// naming its `LANGUAGE`), with a Skeleton-like stream of another kind
/// between them that the reader skips. The English stream lasts 10 s and
/// the German one 12 s, both past a 312-sample pre-skip.
///
/// # Panics
///
/// Never: the fixed sizes all fit their fields.
#[must_use]
pub fn two_language_ogg_opus() -> Vec<u8> {
    let head = || {
        let mut head = b"OpusHead".to_vec();
        head.extend_from_slice(&[1, 2]);
        head.extend_from_slice(&312u16.to_le_bytes());
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&0i16.to_le_bytes());
        head.push(0);
        head
    };
    let tags = |items: &[&str]| {
        let mut tags = b"OpusTags".to_vec();
        tags.extend(comments(items));
        tags
    };
    let (en, other, de) = (0x0000_0E01_u32, 0x0000_0B02_u32, 0x0000_0D03_u32);
    let mut file = ogg_page(0x02, 0, en, &[&head()]);
    file.extend(ogg_page(0x02, 0, other, &[b"fishead\0rest"]));
    file.extend(ogg_page(0x02, 0, de, &[&head()]));
    file.extend(ogg_page(
        0,
        0,
        en,
        &[&tags(&["TITLE=The Book", "LANGUAGE=en"])],
    ));
    file.extend(ogg_page(0, 0, other, &[b"\0"]));
    file.extend(ogg_page(
        0,
        0,
        de,
        &[&tags(&["TITLE=Das Buch", "LANGUAGE=de"])],
    ));
    file.extend(ogg_page(0x04, 312 + 480_000, en, &[&[0xF8]]));
    file.extend(ogg_page(0x04, 0, other, &[b"\0"]));
    file.extend(ogg_page(0x04, 312 + 576_000, de, &[&[0xF8]]));
    file
}

/// One EBML element: `id` (as the Matroska specification writes it,
/// marker bits included) around `body`, with an eight-byte size.
///
/// # Panics
///
/// Never: ids are at most four bytes and sizes fit eight.
#[must_use]
pub fn ebml(id: u32, body: &[u8]) -> Vec<u8> {
    let id_bytes = id.to_be_bytes();
    let skip = id_bytes.iter().take_while(|&&b| b == 0).count().min(3);
    let mut out = id_bytes[skip..].to_vec();
    let size = u64::try_from(body.len()).expect("size fits");
    // An eight-byte size: the marker 0x01 then seven bytes of value.
    out.push(0x01);
    out.extend(&size.to_be_bytes()[1..]);
    out.extend(body);
    out
}

/// An unsigned integer EBML element.
#[must_use]
pub fn ebml_uint(id: u32, value: u64) -> Vec<u8> {
    ebml(id, &value.to_be_bytes())
}

/// A string EBML element.
#[must_use]
pub fn ebml_str(id: u32, value: &str) -> Vec<u8> {
    ebml(id, value.as_bytes())
}

/// An eight-byte float EBML element.
#[must_use]
pub fn ebml_float(id: u32, value: f64) -> Vec<u8> {
    ebml(id, &value.to_be_bytes())
}

/// One audio track of [`matroska_audio`].
#[derive(Debug, Clone)]
pub struct MkaTrack {
    /// `TrackNumber`.
    pub number: u64,
    /// `TrackUID`.
    pub uid: u64,
    /// `Language` (ISO 639-2); `None` leaves it out (`eng` by default).
    pub language: Option<&'static str>,
    /// `LanguageBCP47`, when written.
    pub bcp47: Option<&'static str>,
    /// `Name`, when written.
    pub name: Option<&'static str>,
    /// `FlagDefault`; `None` leaves it out (default 1).
    pub default: Option<bool>,
    /// `FlagOriginal`, when written.
    pub original: Option<bool>,
    /// `FlagCommentary`, when written.
    pub commentary: bool,
    /// `CodecID`.
    pub codec_id: &'static str,
    /// `CodecPrivate`, when written.
    pub private: Vec<u8>,
    /// Sampling frequency and channels.
    pub rate_hz: f64,
    /// Channels.
    pub channels: u64,
    /// The `BPS` and `DURATION` statistics tags, when written.
    pub stats: Option<(&'static str, &'static str)>,
}

impl MkaTrack {
    /// A stereo 48 kHz Opus track `number` (`uid` = `number` × 1000) in
    /// `language`.
    #[must_use]
    pub fn opus(number: u64, language: &'static str) -> Self {
        let mut head = b"OpusHead".to_vec();
        head.extend([1, 2]);
        head.extend(312u16.to_le_bytes());
        head.extend(48_000u32.to_le_bytes());
        head.extend([0, 0, 0]);
        Self {
            number,
            uid: number * 1000,
            language: Some(language),
            bcp47: None,
            name: None,
            default: None,
            original: None,
            commentary: false,
            codec_id: "A_OPUS",
            private: head,
            rate_hz: 48_000.0,
            channels: 2,
            stats: None,
        }
    }
}

/// One chapter of [`matroska_audio`]: its start, the track UIDs it is tied
/// to (none for every track) and its titles with their languages.
#[derive(Debug, Clone)]
pub struct MkaChapter {
    /// Start in milliseconds.
    pub start_ms: u64,
    /// `ChapterTrackUID`s.
    pub tracks: Vec<u64>,
    /// (`ChapString`, language) pairs: a three-letter code is written as
    /// `ChapLanguage`, any other tag as `ChapLanguageBCP47` alone.
    pub titles: Vec<(&'static str, &'static str)>,
}

/// What [`matroska_audio`] writes.
#[derive(Debug, Clone)]
pub struct MkaFile {
    /// `DocType`: `matroska` or `webm`.
    pub doc_type: &'static str,
    /// The segment's title.
    pub title: Option<&'static str>,
    /// Duration in milliseconds.
    pub duration_ms: f64,
    /// Audio tracks, in order.
    pub tracks: Vec<MkaTrack>,
    /// Chapters of one default edition.
    pub chapters: Vec<MkaChapter>,
    /// Book-level (target 50) simple tags.
    pub tags: Vec<(&'static str, &'static str)>,
    /// An attached cover: file name, media type and bytes.
    pub cover: Option<(&'static str, &'static str, Vec<u8>)>,
    /// Write `Tags` and `Attachments` after the cluster, found through the
    /// `SeekHead` (as mkvmerge does with tags), rather than before it.
    pub tail_metadata: bool,
    /// Write the tracks' statistics in a `Tags` element of their own,
    /// after the book's, rather than in the same one.
    pub split_tags: bool,
    /// How many further `Tags` elements, each holding an empty tag, to
    /// write beside the others.
    pub extra_tags: usize,
}

/// A Matroska file with one cluster of fake audio, built from `file`.
///
/// # Panics
///
/// Never: the fixed sizes all fit their fields.
#[must_use]
pub fn matroska_audio(file: &MkaFile) -> Vec<u8> {
    let header = ebml(
        0x1A45_DFA3,
        &[
            ebml_uint(0x4286, 1),
            ebml_uint(0x42F7, 1),
            ebml_uint(0x42F2, 4),
            ebml_uint(0x42F3, 8),
            ebml_str(0x4282, file.doc_type),
            ebml_uint(0x4287, 4),
            ebml_uint(0x4285, 2),
        ]
        .concat(),
    );
    let mut info = vec![
        ebml_uint(0x2A_D7B1, 1_000_000),
        ebml_float(0x4489, file.duration_ms),
    ];
    if let Some(title) = file.title {
        info.push(ebml_str(0x7BA9, title));
    }
    let info = ebml(0x1549_A966, &info.concat());
    let tracks: Vec<u8> = file
        .tracks
        .iter()
        .map(|track| {
            let mut kids = vec![
                ebml_uint(0xD7, track.number),
                ebml_uint(0x73C5, track.uid),
                ebml_uint(0x83, 2),
                ebml_str(0x86, track.codec_id),
            ];
            if let Some(language) = track.language {
                kids.push(ebml_str(0x22_B59C, language));
            }
            if let Some(bcp47) = track.bcp47 {
                kids.push(ebml_str(0x22_B59D, bcp47));
            }
            if let Some(name) = track.name {
                kids.push(ebml_str(0x536E, name));
            }
            if let Some(default) = track.default {
                kids.push(ebml_uint(0x88, u64::from(default)));
            }
            if let Some(original) = track.original {
                kids.push(ebml_uint(0x55AE, u64::from(original)));
            }
            if track.commentary {
                kids.push(ebml_uint(0x55AF, 1));
            }
            if !track.private.is_empty() {
                kids.push(ebml(0x63A2, &track.private));
            }
            kids.push(ebml(
                0xE1,
                &[
                    ebml_float(0xB5, track.rate_hz),
                    ebml_uint(0x9F, track.channels),
                ]
                .concat(),
            ));
            ebml(0xAE, &kids.concat())
        })
        .collect::<Vec<_>>()
        .concat();
    let tracks = ebml(0x1654_AE6B, &tracks);
    let chapters = (!file.chapters.is_empty()).then(|| {
        let atoms: Vec<u8> = file
            .chapters
            .iter()
            .enumerate()
            .map(|(at, chapter)| {
                let mut kids = vec![
                    ebml_uint(0x73C4, u64::try_from(at).expect("fits") + 1),
                    ebml_uint(0x91, chapter.start_ms * 1_000_000),
                ];
                if !chapter.tracks.is_empty() {
                    let uids: Vec<u8> = chapter
                        .tracks
                        .iter()
                        .map(|&uid| ebml_uint(0x89, uid))
                        .collect::<Vec<_>>()
                        .concat();
                    kids.push(ebml(0x8F, &uids));
                }
                for (title, language) in &chapter.titles {
                    let element = if language.len() == 3 && !language.contains('-') {
                        0x437C
                    } else {
                        0x437D
                    };
                    kids.push(ebml(
                        0x80,
                        &[ebml_str(0x85, title), ebml_str(element, language)].concat(),
                    ));
                }
                ebml(0xB6, &kids.concat())
            })
            .collect::<Vec<_>>()
            .concat();
        ebml(
            0x1043_A770,
            &ebml(0x45B9, &[ebml_uint(0x45DB, 1), atoms].concat()),
        )
    });
    let mut tag_list: Vec<u8> = Vec::new();
    if !file.tags.is_empty() {
        let simple: Vec<u8> = file
            .tags
            .iter()
            .map(|(name, value)| {
                ebml(
                    0x67C8,
                    &[ebml_str(0x45A3, name), ebml_str(0x4487, value)].concat(),
                )
            })
            .collect::<Vec<_>>()
            .concat();
        tag_list.extend(ebml(
            0x7373,
            &[ebml(0x63C0, &ebml_uint(0x68CA, 50)), simple].concat(),
        ));
    }
    let mut stats_list: Vec<u8> = Vec::new();
    for track in &file.tracks {
        if let Some((bps, duration)) = track.stats {
            let simple = [
                ebml(
                    0x67C8,
                    &[ebml_str(0x45A3, "BPS"), ebml_str(0x4487, bps)].concat(),
                ),
                ebml(
                    0x67C8,
                    &[ebml_str(0x45A3, "DURATION"), ebml_str(0x4487, duration)].concat(),
                ),
            ]
            .concat();
            stats_list.extend(ebml(
                0x7373,
                &[ebml(0x63C0, &ebml_uint(0x63C5, track.uid)), simple].concat(),
            ));
        }
    }
    let lists = if file.split_tags {
        vec![tag_list, stats_list]
    } else {
        vec![[tag_list, stats_list].concat()]
    };
    let empty_tag = ebml(0x7373, &ebml(0x63C0, &[]));
    let tags: Vec<Vec<u8>> = lists
        .into_iter()
        .filter(|list| !list.is_empty())
        .chain(std::iter::repeat_n(empty_tag, file.extra_tags))
        .map(|list| ebml(0x1254_C367, &list))
        .collect();
    let attachments = file.cover.as_ref().map(|(name, media_type, bytes)| {
        ebml(
            0x1941_A469,
            &ebml(
                0x61A7,
                &[
                    ebml_str(0x466E, name),
                    ebml_str(0x4660, media_type),
                    ebml(0x465C, bytes),
                    ebml_uint(0x46AE, 1),
                ]
                .concat(),
            ),
        )
    });
    // A cluster with a timestamp and one simple block of fake audio.
    let cluster = ebml(
        0x1F43_B675,
        &[
            ebml_uint(0xE7, 0),
            ebml(0xA3, &[0x81, 0, 0, 0x80, 0xF8, 0xFF, 0xFE]),
        ]
        .concat(),
    );
    let mut before: Vec<Vec<u8>> = vec![info, tracks];
    before.extend(chapters);
    let mut after: Vec<Vec<u8>> = Vec::new();
    let tail: Vec<Vec<u8>> = tags.into_iter().chain(attachments).collect();
    if file.tail_metadata {
        after = tail;
    } else {
        before.extend(tail);
    }
    // The seek head comes first; its positions are relative to the
    // segment body and its own size is fixed by the number of entries.
    let ids = |elements: &[Vec<u8>]| -> Vec<u32> {
        elements
            .iter()
            .map(|element| {
                let len = usize::try_from((element[0].leading_zeros()) + 1).expect("fits");
                element[..len]
                    .iter()
                    .fold(0u32, |id, &byte| (id << 8) | u32::from(byte))
            })
            .collect()
    };
    let seek_entry = |id: u32, position: u64| {
        ebml(
            0x4DBB,
            &[
                ebml_uint(0x53AB, u64::from(id)),
                ebml_uint(0x53AC, position),
            ]
            .concat(),
        )
    };
    let all: Vec<(u32, usize)> = {
        let mut at = 0usize;
        let mut positions = Vec::new();
        for (id, element) in ids(&before).into_iter().zip(&before) {
            positions.push((id, at));
            at += element.len();
        }
        at += cluster.len();
        for (id, element) in ids(&after).into_iter().zip(&after) {
            positions.push((id, at));
            at += element.len();
        }
        positions
    };
    let seek_len = ebml(
        0x114D_9B74,
        &all.iter()
            .map(|&(id, _)| seek_entry(id, 0))
            .collect::<Vec<_>>()
            .concat(),
    )
    .len();
    let seek_head = ebml(
        0x114D_9B74,
        &all.iter()
            .map(|&(id, at)| seek_entry(id, u64::try_from(seek_len + at).expect("fits")))
            .collect::<Vec<_>>()
            .concat(),
    );
    let mut body = seek_head;
    for element in before {
        body.extend(element);
    }
    body.extend(cluster);
    for element in after {
        body.extend(element);
    }
    let mut out = header;
    out.extend(ebml(0x1853_8067, &body));
    out
}

/// A two-language Matroska audiobook: English (default, original) and
/// Spanish Opus tracks, three chapters titled in both languages with a
/// fourth tied to the Spanish track alone, book tags, per-track
/// statistics, and a JPEG cover; tags and cover after the audio.
#[must_use]
pub fn two_language_matroska() -> Vec<u8> {
    let mut en = MkaTrack::opus(1, "eng");
    en.name = Some("English");
    en.original = Some(true);
    en.stats = Some(("64000", "00:10:00.000000000"));
    let mut es = MkaTrack::opus(2, "spa");
    es.bcp47 = Some("es-MX");
    es.default = Some(false);
    es.original = Some(false);
    es.stats = Some(("48000", "00:11:00.000000000"));
    matroska_audio(&MkaFile {
        doc_type: "matroska",
        title: Some("Segment Title"),
        duration_ms: 660_000.0,
        tracks: vec![en, es],
        chapters: vec![
            MkaChapter {
                start_ms: 0,
                tracks: Vec::new(),
                titles: vec![("Opening", "eng"), ("Apertura", "spa")],
            },
            MkaChapter {
                start_ms: 300_000,
                tracks: Vec::new(),
                titles: vec![("Middle", "eng"), ("Medio", "spa")],
            },
            MkaChapter {
                start_ms: 600_000,
                tracks: vec![2000],
                titles: vec![("Epílogo", "spa")],
            },
        ],
        tags: vec![
            ("TITLE", "The Book"),
            ("ARTIST", "An Author"),
            ("NARRATED_BY", "A Reader"),
        ],
        cover: Some((
            "cover.jpg",
            "image/jpeg",
            vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 4],
        )),
        tail_metadata: true,
        split_tags: false,
        extra_tags: 0,
    })
}
