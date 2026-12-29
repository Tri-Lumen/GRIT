//! End-to-end tests: media is generated with ffmpeg and checked with ffprobe.

use grit_media::*;
use grit_types::Image;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Temp {
        let p = std::env::temp_dir().join(format!("grit-media-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Temp(p)
    }
    fn path(&self, n: &str) -> PathBuf {
        self.0.join(n)
    }
    fn entries(&self, sub: &str) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.0.join(sub))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run<S: AsRef<OsStr>>(exe: &Path, args: &[S]) -> Vec<u8> {
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(std::process::Stdio::null());
    trace(&format!("test: {cmd:?}"));
    let out = cmd.output().unwrap();
    trace("test: done");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// Printed only when `GRIT_TRACE` is set, to find a stalled subprocess on CI.
fn trace(line: &str) {
    if std::env::var_os("GRIT_TRACE").is_some() {
        eprintln!("{line}");
    }
}

fn gen(args: &str, out: &Path) {
    let mut a: Vec<&str> = vec!["-v", "error", "-y"];
    a.extend(args.split_whitespace());
    a.push(out.to_str().unwrap());
    run(&Tools::locate().unwrap().ffmpeg, &a);
}

/// `entry` from ffprobe for the selected stream, e.g. ("v:0", "stream=width").
fn ffprobe(path: &Path, select: &str, entry: &str) -> String {
    let out = run(
        &Tools::locate().unwrap().ffprobe,
        &[
            "-v", "error", "-count_frames", "-select_streams", select, "-show_entries", entry,
            "-of", "default=nw=1:nk=1", path.to_str().unwrap(),
        ],
    );
    String::from_utf8(out).unwrap().trim().to_string()
}

fn duration(path: &Path, select: &str) -> f64 {
    ffprobe(path, select, "stream=duration").parse().unwrap()
}

fn gradient(w: u32, h: u32, shift: u32) -> Image {
    let mut img = Image::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let v = if ((x + y + shift) / 8).is_multiple_of(2) { 255 } else { 0 };
            img.put(x, y, [v, v, v, 255]);
        }
    }
    img
}

/// Peak absolute sample of `[from, to)` seconds.
fn peak(a: &AudioData, from: f64, to: f64) -> f32 {
    let i = |t: f64| ((t * a.sample_rate as f64) as usize).min(a.samples.len());
    a.samples[i(from)..i(to)].iter().fold(0.0, |m, s| m.max(s.abs()))
}

#[test]
fn decodes_wav_mp3_m4a() {
    let t = Temp::new("decode");
    for (name, codec) in [("a.wav", "pcm_s16le"), ("a.mp3", "libmp3lame"), ("-b:c.m4a", "aac")] {
        let p = t.path(name);
        gen(&format!("-f lavfi -i sine=frequency=440:duration=2 -ac 2 -c:a {codec}"), &p);
        let a = decode_audio(&p).unwrap();
        assert!((a.duration() - 2.0).abs() < 0.1, "{name}: {}", a.duration());
        assert!(peak(&a, 0.5, 1.5) > 0.05);
    }
    assert!(matches!(decode_audio(&t.path("nope.wav")), Err(Error::Invalid(_))));
    std::fs::write(t.path("junk.mp3"), b"not audio at all").unwrap();
    assert!(matches!(decode_audio(&t.path("junk.mp3")), Err(Error::Ffmpeg { .. })));
}

#[test]
fn analyses_bands_and_tempo_from_files() {
    let t = Temp::new("analyse");
    for (freq, loud) in [(80, 0), (1000, 1), (9000, 2)] {
        let p = t.path(&format!("{freq}.wav"));
        gen(&format!("-f lavfi -i sine=frequency={freq}:duration=2"), &p);
        let l = AudioAnalysis::from_file(&p).unwrap().levels_at(1.0);
        let v = [l.bass, l.mid, l.high];
        assert!(v[loud] > 0.8, "{freq}: {v:?}");
        assert!((0..3).all(|b| b == loud || v[b] < 0.3), "{freq}: {v:?}");
    }
    // A 60 ms burst every half second = 120 BPM, through a lossy codec.
    let p = t.path("beat.mp3");
    gen("-f lavfi -i aevalsrc=sin(2*PI*150*t)*lt(mod(t\\,0.5)\\,0.06):d=16:s=44100", &p);
    let a = AudioAnalysis::from_file(&p).unwrap();
    let bpm = a.bpm().unwrap();
    assert!((bpm - 120.0).abs() < 0.6, "{bpm}");
    for b in a.beats() {
        let err = (b + 0.25).rem_euclid(0.5) - 0.25;
        assert!(err.abs() < 0.05, "beat at {b}");
    }
}

#[test]
fn probes_and_reads_containers() {
    let t = Temp::new("read");
    for (name, codec) in [("v.mp4", "libx264"), ("v.mov", "mpeg4"), ("v.webm", "libvpx-vp9")] {
        let p = t.path(name);
        gen(&format!("-f lavfi -i testsrc=size=320x240:rate=24:duration=1 -pix_fmt yuv420p -c:v {codec}"), &p);
        let info = probe(&p).unwrap();
        assert_eq!((info.width, info.height, info.has_audio), (320, 240, false), "{name}");
        assert!((info.fps - 24.0).abs() < 0.01 && (info.duration - 1.0).abs() < 0.1, "{info:?}");
        let frames: Vec<Image> = FrameReader::open(&p, ReadOptions::default()).unwrap().map(|f| f.unwrap()).collect();
        assert_eq!(frames.len(), 24, "{name}");
        assert_eq!((frames[0].width, frames[0].height, frames[0].data.len()), (320, 240, 320 * 240 * 4));
    }
    let small = ReadOptions { max_size: Some((100, 100)), fps: Some(12.0), start: 0.0 };
    let r = FrameReader::open(&t.path("v.mp4"), small).unwrap();
    assert_eq!(r.size(), (100, 75));
    assert_eq!(r.count(), 12);
    // Early drop must not hang.
    let mut r = FrameReader::open(&t.path("v.mp4"), ReadOptions::default()).unwrap();
    r.next_frame().unwrap();
    drop(r);
}

#[test]
fn rotated_video_reports_display_size() {
    let t = Temp::new("rotate");
    let (flat, turned) = (t.path("flat.mp4"), t.path("turned.mp4"));
    gen("-f lavfi -i testsrc=size=320x240:rate=10:duration=1 -pix_fmt yuv420p", &flat);
    gen(&format!("-display_rotation 90 -i {} -c copy", flat.display()), &turned);
    let info = probe(&turned).unwrap();
    assert_eq!((info.width, info.height), (240, 320));
    let f = FrameReader::open(&turned, ReadOptions::default()).unwrap().next().unwrap().unwrap();
    assert_eq!((f.width, f.height), (240, 320));
}

/// Leading dash, space and (where the OS allows it) a colon.
const ODD: &str = if cfg!(windows) { "-odd out 1.mp4" } else { "-odd out:1.mp4" };

#[test]
fn mp4_with_odd_size() {
    let t = Temp::new("mp4");
    let out = t.path(ODD);
    let opts = Mp4Options { bitrate: Some(500_000), audio: None };
    let mut e = Encoder::mp4(&out, 101, 75, 25.0, opts).unwrap();
    for i in 0..25 {
        e.push(&gradient(101, 75, i)).unwrap();
    }
    assert!(e.push(&Image::new(10, 10)).is_err());
    assert_eq!(e.finish().unwrap(), 25);
    assert_eq!(
        ffprobe(&out, "v:0", "stream=codec_name,width,height,pix_fmt,r_frame_rate,nb_read_frames")
            .lines().collect::<Vec<_>>(),
        ["h264", "102", "76", "yuv420p", "25/1", "25"]
    );
    assert_eq!(t.entries("."), [ODD]);
}

fn encode_with_audio(t: &Temp, name: &str, track: AudioTrack) -> (PathBuf, AudioData) {
    let out = t.path(name);
    let mut e = Encoder::mp4(&out, 64, 64, 20.0, Mp4Options { bitrate: None, audio: Some(track) }).unwrap();
    for i in 0..60 {
        e.push(&gradient(64, 64, i)).unwrap();
    }
    e.finish().unwrap();
    assert_eq!(ffprobe(&out, "a:0", "stream=codec_name"), "aac");
    assert!((duration(&out, "v:0") - 3.0).abs() < 0.05);
    let a = decode_audio(&out).unwrap();
    assert!(a.duration() < 3.15, "{name}: audio overruns ({})", a.duration());
    (out, a)
}

#[test]
fn mux_loop_offset_and_trim() {
    let t = Temp::new("mux");
    let short = t.path("short.wav");
    gen("-f lavfi -i sine=duration=1", &short);
    let track = |offset, looped| AudioTrack { path: short.clone(), offset, looped };

    let (_, a) = encode_with_audio(&t, "loop.mp4", track(0.0, true));
    assert!(a.duration() > 2.9 && peak(&a, 2.3, 2.8) > 0.05);

    let (_, a) = encode_with_audio(&t, "once.mp4", track(0.0, false));
    assert!(peak(&a, 0.2, 0.8) > 0.05 && peak(&a, 1.3, 2.8) < 0.01);

    let (_, a) = encode_with_audio(&t, "delay.mp4", track(1.0, false));
    assert!(peak(&a, 0.1, 0.9) < 0.01 && peak(&a, 1.2, 1.8) > 0.05);

    // Skip into a track that is silent for its first second.
    let late = t.path("late.wav");
    gen("-f lavfi -i aevalsrc=sin(2*PI*440*t)*gte(t\\,1):d=4", &late);
    let (_, a) = encode_with_audio(&t, "skip.mp4", AudioTrack { path: late, offset: -1.0, looped: false });
    assert!(peak(&a, 0.1, 0.5) > 0.5);
}

#[test]
fn gif_and_png_sequence() {
    let t = Temp::new("gifpng");
    std::fs::create_dir(t.path("g %d")).unwrap();
    let gif = t.path("g %d/a.gif");
    let mut e = Encoder::gif(&gif, 33, 21, 10.0).unwrap();
    for i in 0..5 {
        e.push(&gradient(33, 21, i * 3)).unwrap();
    }
    e.finish().unwrap();
    assert_eq!(
        ffprobe(&gif, "v:0", "stream=codec_name,width,height,nb_read_frames").lines().collect::<Vec<_>>(),
        ["gif", "33", "21", "5"]
    );
    // Two-colour frames survive exactly.
    let back = FrameReader::open(&gif, ReadOptions::default()).unwrap().next().unwrap().unwrap();
    assert_eq!(back, gradient(33, 21, 0));

    let dir = t.path("seq 100%d");
    let mut e = Encoder::png_sequence(&dir, 33, 21).unwrap();
    for i in 0..3 {
        e.push(&gradient(33, 21, i)).unwrap();
    }
    e.finish().unwrap();
    assert_eq!(t.entries("seq 100%d"), ["frame_000001.png", "frame_000002.png", "frame_000003.png"]);
    let png = dir.join("frame_000003.png");
    let raw = run(
        &Tools::locate().unwrap().ffmpeg,
        &["-v", "error", "-pattern_type", "none", "-i", png.to_str().unwrap(), "-f", "rawvideo", "-pix_fmt", "rgba", "-"],
    );
    assert_eq!(raw, gradient(33, 21, 2).data);
}

#[test]
fn cancel_removes_partial_output() {
    let t = Temp::new("cancel");
    let out = t.path("c.mp4");
    std::fs::write(&out, b"previous").unwrap();
    let frame = gradient(320, 240, 0);

    let mut e = Encoder::mp4(&out, 320, 240, 30.0, Mp4Options::default()).unwrap();
    for _ in 0..30 {
        e.push(&frame).unwrap();
    }
    e.cancel();

    let mut e = Encoder::gif(&t.path("c.gif"), 320, 240, 30.0).unwrap();
    e.push(&frame).unwrap();
    let token = e.cancel_token();
    std::thread::spawn(move || token.cancel()).join().unwrap();
    assert!(matches!(e.push(&frame), Err(Error::Cancelled)));
    assert!(matches!(e.finish(), Err(Error::Cancelled)));

    let mut e = Encoder::png_sequence(&t.path("frames"), 320, 240).unwrap();
    e.push(&frame).unwrap();
    drop(e);

    assert!(Encoder::mp4(&out, 320, 240, 30.0, Mp4Options::default()).unwrap().finish().is_err());

    assert_eq!(t.entries("."), ["c.mp4", "frames"]);
    assert!(t.entries("frames").is_empty());
    assert_eq!(std::fs::read(&out).unwrap(), b"previous");
}

#[test]
fn prores_keeps_alpha() {
    let dir = std::env::temp_dir().join(format!("grit-prores-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("a.mov");
    let mut frame = Image::filled(64, 48, [200, 40, 40, 255]);
    for y in 0..48 {
        for x in 0..32 {
            frame.put(x, y, [0, 0, 0, 0]);
        }
    }
    let mut e = Encoder::prores(&out, 64, 48, 10.0, None).unwrap();
    e.push(&frame).unwrap();
    e.push(&frame).unwrap();
    assert_eq!(e.finish().unwrap(), 2);
    let mut r = FrameReader::open(&out, ReadOptions { max_size: None, fps: None, start: 0.0 }).unwrap();
    let back = r.next_frame().unwrap().unwrap();
    assert!(back.get(5, 5)[3] < 8, "{:?}", back.get(5, 5));
    assert!(back.get(50, 5)[3] > 247);
    std::fs::remove_dir_all(dir).unwrap();
}
