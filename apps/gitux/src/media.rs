//! Sounds in a diff: each side's length, format and size, a waveform, and a
//! button to play it. A click on the waveform plays from there. Decoding runs
//! off the UI thread; one sound plays at a time.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune::{AudioClip, AudioClipPlayer, El, col, el, row, text};

use crate::diff_tools::{Which, human_size};
use crate::{State, icons, style};

/// Extensions played as sounds rather than shown as a binary note.
const SOUNDS: [&str; 11] = [
  "wav", "mp3", "ogg", "oga", "opus", "flac", "m4a", "aac", "aif", "aiff", "mka"
];

/// How many bars a waveform draws.
const BARS: usize = 120;

pub(crate) fn is_sound(path: &str) -> bool {
  let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
  ext.is_some_and(|e| SOUNDS.contains(&e.as_str()))
}

/// A decoded sound and its waveform: each bar the loudest sample in its slice,
/// 0 to 1.
#[derive(Clone)]
pub(crate) struct Sound {
  pub clip: AudioClip,
  pub peaks: Vec<f32>
}

/// How many sounds have finished decoding, so `poll` can tell one just did.
static DECODED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One side, decoding (`None`) or decoded.
pub(crate) type Slot = Arc<Mutex<Option<Result<Sound, String>>>>;

/// A sound diff's two sides; `None` where the file doesn't exist.
pub(crate) type Sounds = (Option<Slot>, Option<Slot>);

/// The sound playing, or paused part way.
pub(crate) struct Playing {
  pub which: Which,
  /// 0 before, 1 after.
  pub side: usize,
  pub player: AudioClipPlayer,
  /// Cleared to stop the thread that redraws while it plays.
  live: Arc<AtomicBool>
}

impl Drop for Playing {
  fn drop(&mut self) {
    self.live.store(false, Ordering::Relaxed);
    self.player.stop();
  }
}

/// The loudest sample in each of `bars` slices of `samples` (interleaved
/// across `channels`).
pub(crate) fn peaks(samples: &[f32], channels: usize, bars: usize) -> Vec<f32> {
  let frames = samples.len() / channels.max(1);
  if frames == 0 || bars == 0 {
    return vec![0.0; bars];
  }
  (0..bars)
    .map(|i| {
      let (a, b) = (
        i * frames / bars,
        ((i + 1) * frames / bars).max(i * frames / bars + 1)
      );
      samples[a * channels..(b * channels).min(samples.len())]
        .iter()
        .fold(0.0f32, |m, s| m.max(s.abs()))
        .min(1.0)
    })
    .collect()
}

/// `bytes` decoded on another thread into a slot, waking the window when done.
fn decode(bytes: Vec<u8>, waker: Option<rune::Waker>) -> Slot {
  let slot: Slot = Arc::new(Mutex::new(None));
  let out = slot.clone();
  std::thread::spawn(move || {
    let r = AudioClip::decode(bytes)
      .map(|clip| {
        let peaks = peaks(clip.samples(), clip.channels().into(), BARS);
        Sound { clip, peaks }
      })
      .map_err(|e| e.to_string());
    *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
    DECODED.fetch_add(1, Ordering::Relaxed);
    if let Some(w) = waker {
      w();
    }
  });
  slot
}

fn read(slot: &Slot) -> Option<Result<Sound, String>> {
  slot.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A position in a sound `total` long: [`clock`], with tenths of a second
/// when it is under ten seconds (`0:00.3 / 0:00.8`).
fn clock_in(d: Duration, total: Duration) -> String {
  if total < Duration::from_secs(10) {
    let tenths = d.as_millis() / 100;
    format!("0:{:02}.{}", tenths / 10, tenths % 10)
  } else {
    clock(d)
  }
}

/// `0:03`, `1:24`, `1:02:07`.
pub(crate) fn clock(d: Duration) -> String {
  let s = d.as_secs();
  match s {
    0..3600 => format!("{}:{:02}", s / 60, s % 60),
    _ => format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
  }
}

/// `44.1 kHz stereo`, `48 kHz mono`.
fn format(clip: &AudioClip) -> String {
  let rate = clip.sample_rate() as f64 / 1000.0;
  let rate = if rate.fract() == 0.0 {
    format!("{rate:.0}")
  } else {
    format!("{rate:.1}")
  };
  let ch = match clip.channels() {
    1 => "mono".to_string(),
    2 => "stereo".to_string(),
    n => format!("{n} channels")
  };
  format!("{rate} kHz {ch}")
}

impl State {
  fn sounds_of(&self, w: Which) -> Option<&Sounds> {
    match w {
      Which::Commit => self.diff_sounds.as_ref(),
      Which::File => self.file_view.diff_sounds.as_ref()
    }
  }

  /// Starts decoding the two sides of a sound file, when diff `w` is of one,
  /// and stops what `w` was playing.
  pub(crate) fn load_diff_sounds(&mut self, w: Which) {
    if self.playing.as_ref().is_some_and(|p| p.which == w) {
      self.playing = None;
    }
    let waker = self.waker.clone();
    let sounds = self.source_of(w).and_then(|(c, v)| {
      if !is_sound(&c.path) {
        return None;
      }
      let load = |b: &Option<Vec<u8>>| {
        b.as_ref()
          .filter(|b| !b.is_empty())
          .map(|b| decode(b.clone(), waker.clone()))
      };
      Some((load(&v.old), load(&v.new)))
    });
    match w {
      Which::Commit => self.diff_sounds = sounds,
      Which::File => self.file_view.diff_sounds = sounds
    }
  }

  /// Plays or pauses side `side` of diff `w`; from `at` (0 to 1 through it)
  /// when given.
  pub(crate) fn play_sound(&mut self, w: Which, side: usize, at: Option<f32>) {
    let waker = self.waker.clone();
    if let Some(p) = &mut self.playing &&
      p.which == w &&
      p.side == side
    {
      let total = p.player.total_frames();
      match at {
        Some(f) => {
          p.player
            .seek_frame((f.clamp(0.0, 1.0) as f64 * total as f64) as u64);
          if !p.on() {
            p.resume(waker);
          }
        }
        None if p.on() => p.pause(),
        None => {
          if p.player.frame_position() >= total {
            p.player.seek_frame(0);
          }
          p.resume(waker);
        }
      }
      return;
    }
    let Some(sound) = self
      .sounds_of(w)
      .and_then(|(a, b)| if side == 0 { a.as_ref() } else { b.as_ref() })
      .and_then(read)
      .and_then(Result::ok)
    else {
      return;
    };
    self.playing = None;
    match AudioClipPlayer::open(sound.clip) {
      Ok(player) => {
        if let Some(f) = at {
          player.seek_frame((f.clamp(0.0, 1.0) as f64 * player.total_frames() as f64) as u64);
        }
        let mut p = Playing {
          which: w,
          side,
          player,
          live: Arc::new(AtomicBool::new(false))
        };
        p.resume(waker);
        self.playing = Some(p);
      }
      Err(e) => self.notice = Some(format!("Can't play this sound: {e}"))
    }
  }
}

impl State {
  /// Whether the playing sound moved, so the window rebuilds to move its
  /// playhead: a wake alone redraws nothing unless `poll` says something
  /// changed. Marks the sound stopped once it has played to its end.
  pub(crate) fn poll_sound(&mut self) -> bool {
    let decoded = DECODED.load(Ordering::Relaxed);
    let fresh = decoded != self.sounds_decoded;
    self.sounds_decoded = decoded;
    let Some(p) = &self.playing else { return fresh };
    if !p.on() {
      return fresh;
    }
    if p.player.frame_position() >= p.player.total_frames() {
      p.live.store(false, Ordering::Relaxed);
    }
    true
  }
}

impl Playing {
  /// Whether it was told to play and hasn't reached the end or been paused.
  /// (The player itself only says it plays once its output has started, a
  /// moment after.)
  pub(crate) fn on(&self) -> bool {
    self.live.load(Ordering::Relaxed)
  }

  fn pause(&self) {
    self.live.store(false, Ordering::Relaxed);
    self.player.pause();
  }

  /// Plays, redrawing about 30 times a second to move the playhead until it
  /// reaches the end or is paused.
  fn resume(&mut self, waker: Option<rune::Waker>) {
    // A fresh flag, so a redraw loop from an earlier play stops for good.
    self.live.store(false, Ordering::Relaxed);
    let live = Arc::new(AtomicBool::new(true));
    self.live = live.clone();
    self.player.play();
    let Some(waker) = waker else { return };
    let player = self.player.clone();
    std::thread::spawn(move || {
      while live.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(33));
        if player.frame_position() >= player.total_frames() {
          live.store(false, Ordering::Relaxed);
        }
        waker();
      }
    });
  }
}

fn play_button(w: Which, side: usize, playing: bool) -> El {
  row()
    .key(format!("sound-play:{w:?}:{side}"))
    .size(34.0, 34.0)
    .center()
    .radius(17.0)
    .fill(style::raised())
    .hover(style::line())
    .help(if playing { "Pause" } else { "Play" })
    .on_press(move |s: &mut State| s.play_sound(w, side, None))
    .child(
      rune::icon(if playing { &icons::PAUSE } else { &icons::PLAY }, 15.0).color(style::text())
    )
}

fn waveform(w: Which, side: usize, peaks: &[f32], played: Option<f32>) -> El {
  const H: f32 = 64.0;
  let n = peaks.len().max(1);
  let mut r = row()
    .key(format!("sound-wave:{w:?}:{side}"))
    .grow(1.0)
    .min_w(0.0)
    .h(H)
    .gap(1.0);
  for (i, p) in peaks.iter().enumerate() {
    let at = i as f32 / n as f32;
    let heard = played.is_some_and(|f| at < f);
    r = r.child(
      col()
        .key(format!("sound-bar:{w:?}:{side}:{i}"))
        .grow(1.0)
        .w(0.0)
        .h_full()
        .center()
        .on_press(move |s: &mut State| s.play_sound(w, side, Some(at)))
        .child(
          el()
            .w_full()
            .h((p * H).max(2.0))
            .radius(1.0)
            .fill(if heard {
              style::text()
            } else {
              style::faint().alpha(0.55)
            })
        )
    );
  }
  r
}

/// The two sides of a sound, side by side; `None` unless diff `w` is of one.
pub(crate) fn sound_card(s: &State, w: Which) -> Option<El> {
  let (old, new) = s.sounds_of(w)?;
  let (_, v) = s.source_of(w)?;
  let side = |i: usize, label: &str, slot: &Option<Slot>, bytes: &Option<Vec<u8>>| -> El {
    let mut info = label.to_string();
    let body = match slot.as_ref().map(read) {
      None => col()
        .w_full()
        .h(64.0)
        .center()
        .child(text("None").font(style::BODY).color(style::faint())),
      Some(None) => col()
        .w_full()
        .h(64.0)
        .center()
        .child(text("Reading…").font(style::BODY).color(style::faint())),
      Some(Some(Err(_))) => col().w_full().h(64.0).center().child(
        text("Can't read this sound")
          .font(style::BODY)
          .color(style::faint())
      ),
      Some(Some(Ok(sound))) => {
        info.push_str(&format!(
          " · {} · {}",
          clock_in(sound.clip.duration(), sound.clip.duration()),
          format(&sound.clip)
        ));
        let playing = s.playing.as_ref().filter(|p| p.which == w && p.side == i);
        let total = sound.clip.duration();
        let (played, at) = match playing {
          Some(p) => {
            let frames = p.player.total_frames().max(1);
            let f = (p.player.frame_position() as f64 / frames as f64).min(1.0) as f32;
            (Some(f), total.mul_f32(f))
          }
          None => (None, Duration::ZERO)
        };
        let on = playing.is_some_and(Playing::on);
        row()
          .w_full()
          .gap(12.0)
          .items_center()
          .child(play_button(w, i, on))
          .child(waveform(w, i, &sound.peaks, played))
          .child(
            text(format!(
              "{} / {}",
              clock_in(at, total),
              clock_in(total, total)
            ))
            .font(style::MONO_SMALL)
            .color(style::dim())
            .min_w(84.0)
            .align(rune::Align::End)
          )
      }
    };
    if let Some(b) = bytes {
      info.push_str(&format!(" · {}", human_size(b.len())));
    }
    col()
      .key(format!("sound-side:{label}"))
      .w_full()
      .gap(8.0)
      .child(text(info).font(style::SMALL).color(style::dim()))
      .child(
        col()
          .w_full()
          .padding(12.0)
          .radius(style::CONTROL_R)
          .fill(style::field())
          .child(body)
      )
  };
  Some(
    col()
      .key("sound-diff")
      .w_full()
      .grow(1.0)
      .min_h(0.0)
      .padding(16.0)
      .gap(16.0)
      .child(side(0, "Before", old, &v.old))
      .child(side(1, "After", new, &v.new))
  )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
  use super::*;

  #[test]
  fn poll_rebuilds_while_a_sound_plays_and_stops_at_its_end() {
    let clip = AudioClip::from_pcm_f32(8_000, 1, vec![0.1; 800]).unwrap();
    let player = AudioClipPlayer::open_silent(clip).unwrap();
    let mut s = State::default();
    let mut p = Playing {
      which: Which::Commit,
      side: 1,
      player,
      live: Arc::new(AtomicBool::new(false))
    };
    p.resume(None);
    s.playing = Some(p);
    assert!(s.poll_sound(), "a playing sound redraws");
    // Played to its end, it stops of itself.
    if let Some(p) = &s.playing {
      p.player.seek_frame(p.player.total_frames());
    }
    for _ in 0..100 {
      s.poll_sound();
      if !s.playing.as_ref().is_some_and(Playing::on) {
        break;
      }
      std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!s.playing.as_ref().is_some_and(Playing::on), "ended");
    assert!(!s.poll_sound(), "and stops redrawing");
  }

  #[test]
  fn sounds_are_known_by_extension() {
    assert!(is_sound("assets/Hit.WAV") && is_sound("music/theme.ogg"));
    assert!(!is_sound("logo.png") && !is_sound("wav"));
  }

  #[test]
  fn peaks_take_the_loudest_sample_of_each_slice() {
    // Stereo: frames (0.1, -0.5), (0.2, 0.0), (0.0, 0.9), (-0.3, 0.1).
    let s = [0.1, -0.5, 0.2, 0.0, 0.0, 0.9, -0.3, 0.1];
    assert_eq!(peaks(&s, 2, 2), [0.5, 0.9]);
    assert_eq!(peaks(&[], 2, 3), [0.0, 0.0, 0.0]);
  }

  #[test]
  fn lengths_read_like_a_player_shows_them() {
    assert_eq!(clock(Duration::from_millis(3_400)), "0:03");
    assert_eq!(clock(Duration::from_secs(84)), "1:24");
    assert_eq!(clock(Duration::from_secs(3727)), "1:02:07");
    let short = Duration::from_millis(820);
    assert_eq!(clock_in(Duration::from_millis(300), short), "0:00.3");
    assert_eq!(clock_in(short, short), "0:00.8");
    assert_eq!(
      clock_in(Duration::from_secs(5), Duration::from_secs(84)),
      "0:05"
    );
  }
}
