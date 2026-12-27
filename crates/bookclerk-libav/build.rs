//! Builds the pinned FFmpeg release as static, decoders-only libraries and
//! compiles the C shim against it.
//!
//! The source is the release tarball named by [`FFMPEG_VERSION`], fetched
//! once into `OUT_DIR` and checked against [`FFMPEG_SHA256`] before it is
//! unpacked (the digest was taken from a download whose release signature
//! verified against FFmpeg's signing key). It is tried from each of
//! [`FFMPEG_SOURCES`] in turn, so an outage at one host doesn't fail the
//! build; the digest, not the host, is what makes a copy acceptable.
//! `configure` starts from `--disable-everything` and turns on only the
//! decoders, demuxers and parser the comparison tests use, with no programs,
//! protocols, devices, filters, encoders, hardware acceleration, threads or
//! autodetected libraries, and without the GPL or nonfree parts, so the
//! libraries stay LGPL-2.1-or-later.
//!
//! The build needs `curl`, `tar` (with xz), a POSIX shell and `make`. Only
//! Linux gets it, where the comparison tests run; other targets get an
//! empty library.

use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

/// The FFmpeg release built.
const FFMPEG_VERSION: &str = "9.0.2";

/// SHA-256 of `ffmpeg-<FFMPEG_VERSION>.tar.xz`, lowercase hex.
const FFMPEG_SHA256: &str = "8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e";

/// Directories the release tarball is downloaded from, tried in order
/// until one serves a file with [`FFMPEG_SHA256`].
///
/// The first is FFmpeg's own release directory. The others are long-lived
/// distribution source mirrors that keep upstream tarballs byte for byte
/// (Buildroot's source cache and the Linux From Scratch archive at OSU
/// Open Source Lab). A mirror may not carry a new release yet; then it is
/// skipped like an unreachable host.
const FFMPEG_SOURCES: [&str; 3] = [
    "https://ffmpeg.org/releases",
    "https://sources.buildroot.net/ffmpeg",
    "https://ftp.osuosl.org/pub/blfs/conglomeration/ffmpeg",
];

/// Decoders built: AC-3, E-AC-3, the four WMA codecs, AMR-NB and AMR-WB.
const DECODERS: &str = "ac3,eac3,wmav1,wmav2,wmapro,wmalossless,amrnb,amrwb";

/// Demuxers built: ASF (WMA files), raw AC-3/E-AC-3, raw AMR and
/// ISO-BMFF (3GP files carrying AMR).
const DEMUXERS: &str = "asf,ac3,eac3,amr,amrnb,amrwb,mov";

/// Parsers built: AC-3/E-AC-3 framing for the raw streams.
const PARSERS: &str = "ac3";

/// Builds FFmpeg (once per `OUT_DIR`), compiles the shim and emits the
/// link lines.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/shim.c");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        // The library is empty there (the `cfg` in lib.rs), so a workspace
        // build still compiles it without FFmpeg.
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap_or_default());
    let prefix = out.join("ffmpeg-install");
    let args = configure_args(&prefix);
    // The stamp records everything that decides what gets built, so a new
    // release, digest, component list or configure flag rebuilds instead
    // of reusing an old install in the same `OUT_DIR`.
    let fingerprint = format!(
        "{FFMPEG_VERSION}\n{FFMPEG_SHA256}\n{DECODERS}\n{DEMUXERS}\n{PARSERS}\n{}\n",
        args.join("\n")
    );
    let stamp = prefix.join(".built");
    if fs::read_to_string(&stamp).ok().as_deref() != Some(fingerprint.as_str()) {
        if prefix.exists() {
            fs::remove_dir_all(&prefix).unwrap_or_else(|err| panic!("clear install: {err}"));
        }
        let source = fetch_source(&out);
        build_ffmpeg(&out, &source, &args);
        fs::write(&stamp, &fingerprint).unwrap_or_else(|err| panic!("write stamp: {err}"));
        // Only the installed libraries and headers are needed from here
        // on; the source, objects and tarball are about 150 MB.
        for leftover in [source, out.join("ffmpeg-build")] {
            let _ = fs::remove_dir_all(leftover);
        }
        let _ = fs::remove_file(out.join(format!("ffmpeg-{FFMPEG_VERSION}.tar.xz")));
    }
    let include = prefix.join("include");
    cc::Build::new()
        .file("src/shim.c")
        .include(&include)
        .warnings(true)
        .compile("bookclerk_libav_shim");
    let lib = prefix.join("lib");
    println!("cargo:rustc-link-search=native={}", lib.display());
    // Order matters for static linking: users before what they use.
    for name in ["avformat", "avcodec", "avutil"] {
        println!("cargo:rustc-link-lib=static={name}");
    }
    println!("cargo:rustc-link-lib=m");
}

/// Downloads and unpacks the pinned tarball into `out`, returning the
/// source directory.
fn fetch_source(out: &Path) -> PathBuf {
    let name = format!("ffmpeg-{FFMPEG_VERSION}");
    let tarball = out.join(format!("{name}.tar.xz"));
    if !tarball.exists() || digest(&tarball) != FFMPEG_SHA256 {
        let partial = out.join(format!("{name}.tar.xz.part"));
        // A cached tarball that failed the digest is never extracted:
        // only a download that `download` verified replaces it.
        let mut fetched = false;
        let mut failures = Vec::new();
        for base in FFMPEG_SOURCES {
            let url = format!("{base}/{name}.tar.xz");
            match download(&url, &partial) {
                Ok(()) => {
                    fs::rename(&partial, &tarball)
                        .unwrap_or_else(|err| panic!("keep tarball: {err}"));
                    fetched = true;
                    break;
                }
                Err(why) => {
                    // Cargo shows a build script's output when it fails,
                    // so each host's reason reaches the log.
                    println!("ffmpeg source {url}: {why}");
                    failures.push(format!("{url}: {why}"));
                }
            }
        }
        if !fetched {
            panic!(
                "no FFmpeg source served {name}.tar.xz with SHA-256 {FFMPEG_SHA256}:\n{}",
                failures.join("\n")
            );
        }
    }
    let source = out.join(&name);
    if source.exists() {
        fs::remove_dir_all(&source).unwrap_or_else(|err| panic!("clear source: {err}"));
    }
    run(Command::new("tar")
        .arg("-xJf")
        .arg(&tarball)
        .arg("-C")
        .arg(out));
    source
}

/// Downloads `url` to `partial` and checks it against [`FFMPEG_SHA256`].
///
/// # Arguments
///
/// * `url` - the tarball's address on one of [`FFMPEG_SOURCES`].
/// * `partial` - the file the download is written to; it is removed when
///   the download fails or its digest doesn't match.
///
/// # Returns
///
/// `Ok(())` when `partial` holds the pinned tarball, otherwise why not:
/// curl's exit status (it has already printed its own message) or the
/// digest it served instead.
///
/// # Errors
///
/// Returns the reason as text; the caller tries the next source.
///
/// # Panics
///
/// Panics when `curl` can't be started at all, which no other source
/// would fix.
fn download(url: &str, partial: &Path) -> Result<(), String> {
    // A connect timeout keeps a dead host from holding the build for
    // curl's default 75 s per attempt before the next source is tried, and
    // the speed limit ends a transfer that stalls after connecting (under
    // 1 KiB/s for 60 s) without cutting off a slow but moving download.
    let status = Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--connect-timeout", "20"])
        .args(["--speed-limit", "1024", "--speed-time", "60"])
        .args(["--retry", "2", "--retry-delay", "2"])
        .arg("--output")
        .arg(partial)
        .arg(url)
        .status()
        .unwrap_or_else(|err| panic!("spawn curl: {err}"));
    let outcome = if !status.success() {
        Err(format!("curl exited with {status}"))
    } else {
        let got = digest(partial);
        if got == FFMPEG_SHA256 {
            return Ok(());
        }
        Err(format!("served SHA-256 {got}, expected {FFMPEG_SHA256}"))
    };
    let _ = fs::remove_file(partial);
    outcome
}

/// The arguments `configure` runs with, installing under
/// `prefix`.
///
/// # Returns
///
/// Every argument after the `configure` script itself, in order.
fn configure_args(prefix: &Path) -> Vec<String> {
    let mut args = vec![format!("--prefix={}", prefix.display())];
    args.extend(
        [
            "--disable-everything",
            "--disable-programs",
            "--disable-doc",
            "--disable-avdevice",
            "--disable-avfilter",
            "--disable-swscale",
            "--disable-swresample",
            "--disable-network",
            "--disable-protocols",
            "--disable-autodetect",
            "--disable-pthreads",
            "--disable-x86asm",
            "--disable-debug",
            "--enable-static",
            "--disable-shared",
            "--enable-pic",
        ]
        .map(String::from),
    );
    args.push(format!("--enable-decoder={DECODERS}"));
    args.push(format!("--enable-demuxer={DEMUXERS}"));
    args.push(format!("--enable-parser={PARSERS}"));
    let compiler = cc::Build::new().get_compiler();
    args.push(format!("--cc={}", compiler.path().display()));
    if env::var("HOST").unwrap_or_default() != env::var("TARGET").unwrap_or_default() {
        let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
        args.push("--enable-cross-compile".to_string());
        args.push(format!("--arch={arch}"));
        args.push("--target-os=linux".to_string());
    }
    args
}

/// Configures, builds and installs the libraries from `source` with
/// `args`, building in `out/ffmpeg-build`.
fn build_ffmpeg(out: &Path, source: &Path, args: &[String]) {
    let build = out.join("ffmpeg-build");
    if build.exists() {
        fs::remove_dir_all(&build).unwrap_or_else(|err| panic!("clear build dir: {err}"));
    }
    fs::create_dir_all(&build).unwrap_or_else(|err| panic!("create build dir: {err}"));
    let mut configure = Command::new("sh");
    configure
        .arg(source.join("configure"))
        .current_dir(&build)
        .args(args);
    run(without_host_flags(&mut configure));
    let jobs = env::var("NUM_JOBS").unwrap_or_else(|_| "1".to_string());
    for target in [format!("-j{jobs}"), "install".to_string()] {
        let mut make = Command::new("make");
        make.arg(target).current_dir(&build);
        run(without_host_flags(&mut make));
    }
}

/// Lowercase hex SHA-256 of the file at `path`.
fn digest(path: &Path) -> String {
    let mut file =
        fs::File::open(path).unwrap_or_else(|err| panic!("open {}: {err}", path.display()));
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let read = file
            .read(&mut buf)
            .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Clears the C flags a fuzzing or sanitizer build exports for its own
/// code (ClusterFuzzLite sets `-fsanitize=fuzzer-no-link` and the like),
/// so FFmpeg builds plainly. FFmpeg itself is not instrumented; the shim,
/// which `cc` compiles, keeps those flags.
fn without_host_flags(cmd: &mut Command) -> &mut Command {
    for name in ["CFLAGS", "CXXFLAGS", "CPPFLAGS", "LDFLAGS"] {
        cmd.env_remove(name);
    }
    cmd
}

/// Runs `cmd`, panicking with its command line when it fails.
fn run(cmd: &mut Command) {
    let status = cmd
        .status()
        .unwrap_or_else(|err| panic!("spawn {cmd:?}: {err}"));
    if !status.success() {
        panic!("{cmd:?} exited with {status}");
    }
}
