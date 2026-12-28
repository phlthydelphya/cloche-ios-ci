//! The web's camera effects (Auteura's engine, which the web loads from
//! `client/public/vendor/obscura/`) for the Windows app, on the camera's NV12 frames before
//! they go into the call: Mirror my video, Blur background, Auto low light, Reduce grain,
//! Portrait light, and Follow (me or the group). The person mask comes from the same model
//! (`model/README.md`), run on its own thread so the camera never waits for it.
//!
//! Blur fails closed, as the web's: while there is no mask yet, the whole frame is blurred.

mod model;
pub mod people;
pub mod picture;

use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use people::{Box as Person, Mask, People, Reading};
use picture::{Denoise, Frame, Grade, HalfMask, MaskView, Spot, View};

/// Who Follow keeps in the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Follow {
    #[default]
    Off,
    /// Follow me.
    One,
    /// Group follow.
    Group,
}

/// The effects that are on (the web's `Effects`). All off by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    pub blur: bool,
    pub low_light: bool,
    pub grain: bool,
    pub mirror: bool,
    pub light: bool,
    pub follow: Follow,
}

impl Effects {
    pub fn any(&self) -> bool {
        self.blur
            || self.low_light
            || self.grain
            || self.mirror
            || self.light
            || self.follow != Follow::Off
    }

    /// Whether any effect needs the person mask.
    fn needs_mask(&self) -> bool {
        self.blur || self.low_light || self.light || self.follow != Follow::Off
    }

    /// Bits for the C ABI: 1 blur, 2 low light, 4 grain, 8 mirror, 16 portrait light; follow
    /// in bits 5 and 6 (0 off, 1 me, 2 the group).
    pub fn from_bits(bits: u32) -> Self {
        Self {
            blur: bits & 1 != 0,
            low_light: bits & 2 != 0,
            grain: bits & 4 != 0,
            mirror: bits & 8 != 0,
            light: bits & 16 != 0,
            follow: match (bits >> 5) & 3 {
                1 => Follow::One,
                2 => Follow::Group,
                _ => Follow::Off,
            },
        }
    }
}

/// How far Follow zooms in (the web's `FOLLOW_ZOOM`). Following the group zooms back out from
/// here, as far as the whole picture, to fit everyone.
pub const FOLLOW_ZOOM: f32 = 1.5;
/// The portrait light's strength (the web's default).
const LIGHT_INTENSITY: f32 = 0.5;

/// The latest mask the model's thread made, and how many it has made.
#[derive(Default)]
struct Latest {
    mask: Option<Mask>,
    count: u64,
    failed: bool,
}

struct Job {
    rgb: Vec<u8>,
    measure: bool,
}

/// The model's thread: a picture in (dropped when it is busy), masks out.
struct Worker {
    jobs: Option<SyncSender<Job>>,
    latest: Arc<Mutex<Latest>>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn start() -> Self {
        let (jobs, rx) = sync_channel::<Job>(1);
        let latest = Arc::new(Mutex::new(Latest::default()));
        let out = Arc::clone(&latest);
        let thread = std::thread::Builder::new()
            .name("cloche-effects".into())
            .spawn(move || run(&rx, &out))
            .ok();
        if thread.is_none() {
            if let Ok(mut l) = latest.lock() {
                l.failed = true;
            }
        }
        Self {
            jobs: Some(jobs),
            latest,
            thread,
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(jobs: &Receiver<Job>, latest: &Mutex<Latest>) {
    let model = match model::Segmenter::load() {
        Ok(m) => m,
        Err(_) => {
            if let Ok(mut l) = latest.lock() {
                l.failed = true;
            }
            return;
        }
    };
    let mut people = People::new();
    while let Ok(job) = jobs.recv() {
        let Ok(conf) = model.run(&job.rgb) else {
            continue;
        };
        let mask = people.update(&conf, &job.rgb, job.measure);
        if let Ok(mut l) = latest.lock() {
            l.mask = Some(mask);
            l.count += 1;
        }
    }
}

/// Auto light's offsets, eased toward the latest reading.
#[derive(Clone, Copy, Default)]
struct Light {
    ev: f32,
    lift: f32,
    temp: f32,
    tint: f32,
}

/// The effects on a stream of camera frames.
pub struct Engine {
    effects: Effects,
    worker: Option<Worker>,
    mask: Option<Mask>,
    seen: u64,
    denoise: Denoise,
    target: Option<Light>,
    light: Option<Light>,
    spot: Option<Spot>,
    framing: Option<(f32, f32, f32)>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        Self {
            effects: Effects::default(),
            worker: None,
            mask: None,
            seen: 0,
            denoise: Denoise::default(),
            target: None,
            light: None,
            spot: None,
            framing: None,
        }
    }

    pub fn effects(&self) -> Effects {
        self.effects
    }

    /// Moves to these effects. The model's thread starts with the first effect that needs the
    /// mask and stops when none does.
    pub fn set(&mut self, effects: Effects) {
        if !effects.grain {
            self.denoise.reset();
        }
        if !effects.low_light {
            self.target = None;
            self.light = None;
        }
        if !effects.light {
            self.spot = None;
        }
        if effects.follow == Follow::Off {
            self.framing = None;
        }
        if !effects.needs_mask() {
            self.worker = None;
            self.mask = None;
        }
        self.effects = effects;
    }

    /// The model could not be loaded or run: blur stays on the whole frame and the effects
    /// that follow the person do nothing.
    pub fn mask_failed(&self) -> bool {
        self.worker
            .as_ref()
            .and_then(|w| w.latest.lock().ok().map(|l| l.failed))
            .unwrap_or(false)
    }

    /// Runs the effects on one frame, in place. A frame with an odd size, or too small, is
    /// left as it is.
    pub fn process(&mut self, f: &mut Frame) {
        let e = self.effects;
        if !e.any()
            || f.width < 16
            || f.height < 16
            || !f.width.is_multiple_of(2)
            || !f.height.is_multiple_of(2)
        {
            return;
        }
        if e.needs_mask() {
            self.feed(f);
        }
        let mask = self.mask.take();
        {
            let view = mask.as_ref().map(|m| MaskView { data: &m.data });
            let half = view.as_ref().map(|v| HalfMask::new(v, f.width, f.height));
            if e.grain {
                self.denoise.apply(f, half.as_ref());
            }
            if e.blur {
                picture::blur_background(f, view.as_ref().zip(half.as_ref()));
            }
            let grade = self.grade(f, mask.as_ref());
            picture::grade(f, &grade, half.as_ref());
            if e.follow != Follow::Off {
                let v = self.view(f, mask.as_ref());
                picture::crop(f, v);
            }
            if e.mirror {
                picture::mirror(f);
            }
        }
        self.mask = mask;
    }

    /// Hands the model's thread this frame when it is free, and takes its latest mask.
    fn feed(&mut self, f: &Frame) {
        let worker = self.worker.get_or_insert_with(Worker::start);
        if let Some(jobs) = &worker.jobs {
            let job = Job {
                rgb: picture::shrink_rgb(f),
                measure: self.effects.low_light,
            };
            match jobs.try_send(job) {
                Ok(()) | Err(TrySendError::Full(_)) => {}
                Err(TrySendError::Disconnected(_)) => worker.jobs = None,
            }
        }
        if let Ok(l) = worker.latest.lock() {
            if l.count != self.seen {
                self.seen = l.count;
                self.mask = l.mask.clone();
                if let Some(r) = self.mask.as_ref().and_then(|m| m.reading) {
                    self.target = Some(read_light(r));
                }
            }
        }
    }

    /// Exposure and white balance from Auto light, eased frame by frame (about a second), and
    /// the portrait light or Auto light's lift on the person.
    fn grade(&mut self, f: &Frame, mask: Option<&Mask>) -> Grade {
        let mut g = Grade::default();
        let aspect = f.width as f32 / f.height as f32;
        let person = mask.and_then(|m| m.person);
        if self.effects.low_light {
            if let Some(t) = self.target {
                let l = self.light.get_or_insert_with(Light::default);
                l.ev += (t.ev - l.ev) * 0.04;
                l.lift += (t.lift - l.lift) * 0.04;
                l.temp += (t.temp - l.temp) * 0.04;
                l.tint += (t.tint - l.tint) * 0.04;
                g.exposure = l.ev;
                g.temperature = l.temp.clamp(-1.0, 1.0);
                g.tint = l.tint.clamp(-1.0, 1.0);
                // The lift on the person, while the portrait light is off: wide (three face
                // radii) and centred on the face.
                if !self.effects.light && l.lift >= 0.02 {
                    if let Some(b) = person {
                        let r = face_radius(&b, aspect);
                        g.spots.push(Spot {
                            x: b.cx,
                            y: b.top + r * 0.9,
                            r: r * 3.0,
                            intensity: (2f32.powf(l.lift) - 1.0) / 1.1,
                        });
                    }
                }
            }
        }
        if self.effects.light {
            match person {
                Some(b) => {
                    // A point just above the middle of the face, eased so mask jitter doesn't
                    // make the light swim.
                    let r = face_radius(&b, aspect);
                    let t = Spot {
                        x: b.cx,
                        y: b.top + r * 0.9,
                        r: r * 1.7,
                        intensity: LIGHT_INTENSITY,
                    };
                    let s = self.spot.get_or_insert(t);
                    s.x += (t.x - s.x) * 0.15;
                    s.y += (t.y - s.y) * 0.15;
                    s.r += (t.r - s.r) * 0.15;
                    g.spots.push(*s);
                }
                None => self.spot = None,
            }
        }
        g
    }

    /// The part of the frame Follow shows (the web's `_view`): zoomed in by FOLLOW_ZOOM on the
    /// person followed, or out as far as the whole picture to fit the group, eased.
    fn view(&mut self, f: &Frame, mask: Option<&Mask>) -> View {
        let _ = f;
        let followed = mask.and_then(|m| match self.effects.follow {
            Follow::Group => m.group.or(m.person),
            _ => m.person,
        });
        let Some(b) = followed else {
            return match self.framing {
                Some((z, x, y)) => window(z, x, y),
                None => View::WHOLE,
            };
        };
        let group = self.effects.follow == Follow::Group && mask.and_then(|m| m.group).is_some();
        let fit = if group {
            (1.0 / ((b.right - b.left) * 1.3)).clamp(1.0, FOLLOW_ZOOM)
        } else {
            FOLLOW_ZOOM
        };
        let (mut z, mut x, mut y) = self.framing.unwrap_or((fit, 0.5, 0.5));
        if group {
            if (fit - z).abs() > 0.01 {
                z += (fit - z) * 0.03;
            }
        } else {
            z = fit;
        }
        let (w, h) = (1.0 / z, 1.0 / z);
        let (tx, ty) = (b.cx, b.top + h * 0.38);
        if (tx - x).abs() > 0.008 {
            x += (tx - x) * 0.06;
        }
        if (ty - y).abs() > 0.008 {
            y += (ty - y) * 0.06;
        }
        x = x.clamp(w / 2.0, 1.0 - w / 2.0);
        y = y.clamp(h / 2.0, 1.0 - h / 2.0);
        self.framing = Some((z, x, y));
        window(z, x, y)
    }
}

fn window(z: f32, cx: f32, cy: f32) -> View {
    let (w, h) = (1.0 / z, 1.0 / z);
    View {
        w,
        h,
        x: (cx - w / 2.0).clamp(0.0, 1.0 - w),
        y: (cy - h / 2.0).clamp(0.0, 1.0 - h),
    }
}

/// The face's radius in frame heights, from the person's shoulder width.
fn face_radius(b: &Person, aspect: f32) -> f32 {
    ((b.right - b.left) * 0.2 * aspect).clamp(0.07, 0.3)
}

/// Auto light's aim from a reading (the web's `_readLight`): the face brought towards 0.25 in
/// linear light, at most half a stop darker or one and a half brighter, by exposure while the
/// whole picture stays under 0.4 on average and the rest by a lift on the person; the
/// picture's average colour half way to grey.
fn read_light(r: Reading) -> Light {
    let want = (0.25 / r.face.max(1e-4)).log2().clamp(-0.5, 1.5);
    let ev = want.min((0.4 / r.all.max(1e-4)).log2().max(0.0));
    let lift = (want - ev).max(0.0);
    let (mut temp, mut tint) = (0.0, 0.0);
    if r.r > 1e-4 && r.g > 1e-4 && r.b > 1e-4 {
        let (a, b) = (r.g / r.r, r.g / r.b);
        let i = (a + b - 2.0) / (0.16 + 0.36 * (a + b));
        let t = (a - b) * (1.0 - 0.36 * i) / 0.88;
        temp = (t * 0.5).clamp(-0.3, 0.3);
        tint = (i * 0.5).clamp(-0.3, 0.3);
    }
    Light {
        ev,
        lift,
        temp,
        tint,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_round_the_web_s_seven_effects() {
        assert_eq!(Effects::from_bits(0), Effects::default());
        let e = Effects::from_bits(1 | 4 | 8 | (2 << 5));
        assert!(e.blur && e.grain && e.mirror && !e.low_light && !e.light);
        assert_eq!(e.follow, Follow::Group);
        assert_eq!(Effects::from_bits(1 << 5).follow, Follow::One);
    }

    #[test]
    fn a_dim_face_is_brought_up_and_a_bright_room_is_not_burnt() {
        let dim = read_light(Reading {
            face: 0.05,
            r: 0.05,
            g: 0.05,
            b: 0.05,
            all: 0.05,
        });
        assert!(dim.ev > 1.0 && dim.lift < 0.5, "exposure first");
        let window = read_light(Reading {
            face: 0.05,
            r: 0.5,
            g: 0.5,
            b: 0.5,
            all: 0.5,
        });
        assert!(
            window.ev.abs() < 1e-3 && window.lift > 1.0,
            "a lift on the person instead"
        );
        let warm = read_light(Reading {
            face: 0.25,
            r: 0.3,
            g: 0.2,
            b: 0.1,
            all: 0.2,
        });
        assert!(warm.temp < 0.0, "a warm cast is cooled");
    }

    #[test]
    fn with_no_effect_a_frame_is_untouched_and_mirror_alone_needs_no_model() {
        let mut e = Engine::new();
        let mut f = Frame::new(64, 36);
        f.y[0] = 200;
        let before = f.clone();
        e.process(&mut f);
        assert_eq!(f, before);
        e.set(Effects {
            mirror: true,
            ..Effects::default()
        });
        e.process(&mut f);
        assert_eq!(f.y[63], 200);
        assert!(e.worker.is_none());
    }

    #[test]
    fn blur_blurs_everything_before_the_first_mask() {
        let mut e = Engine::new();
        e.set(Effects {
            blur: true,
            ..Effects::default()
        });
        let mut f = Frame::new(128, 72);
        for (i, v) in f.y.iter_mut().enumerate() {
            *v = if (i % 128) / 4 % 2 == 0 { 40 } else { 220 };
        }
        e.process(&mut f);
        let row = &f.y[36 * 128 + 32..36 * 128 + 96];
        assert!(row.iter().max().unwrap() - row.iter().min().unwrap() < 20);
    }

    #[test]
    fn the_model_finds_a_person_and_follow_zooms_in_on_them() {
        // A portrait on a plain wall (testdata/README.md).
        let (w, h) = (256, 144);
        let mut f = Frame::new(w, h);
        f.y.copy_from_slice(include_bytes!("../testdata/person-256x144.y"));
        let mut e = Engine::new();
        e.set(Effects {
            follow: Follow::One,
            ..Effects::default()
        });
        let mut found = None;
        for _ in 0..200 {
            let mut g = f.clone();
            e.process(&mut g);
            if let Some(m) = &e.mask {
                found = m.person;
                if found.is_some() {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!e.mask_failed());
        let b = found.expect("the model sees the person");
        assert!((b.cx - 0.5).abs() < 0.1, "{b:?}");
        let mut g = f.clone();
        e.process(&mut g);
        assert_ne!(g, f, "zoomed in");
    }

    /// How long a 720p frame takes with every effect on (cargo test --release -- --ignored).
    #[test]
    #[ignore]
    fn time_a_720p_frame_with_every_effect() {
        let mut f = Frame::new(1280, 720);
        for (i, v) in f.y.iter_mut().enumerate() {
            *v = (i % 251) as u8;
        }
        let mut e = Engine::new();
        e.set(Effects::from_bits(1 | 2 | 4 | 8 | 16 | 32));
        let mut g = f.clone();
        for _ in 0..10 {
            g.clone_from(&f);
            e.process(&mut g);
        }
        let n = 60;
        let start = std::time::Instant::now();
        for _ in 0..n {
            g.clone_from(&f);
            e.process(&mut g);
        }
        eprintln!(
            "720p, every effect: {:.1} ms a frame",
            start.elapsed().as_secs_f64() * 1e3 / n as f64
        );
    }

    #[test]
    #[ignore]
    fn time_each_effect_at_720p() {
        let mut f = Frame::new(1280, 720);
        for (i, v) in f.y.iter_mut().enumerate() {
            *v = (i % 251) as u8;
        }
        for (name, bits) in [
            ("blur", 1),
            ("low light", 2),
            ("grain", 4),
            ("mirror", 8),
            ("light", 16),
            ("follow", 32),
        ] {
            let mut e = Engine::new();
            e.set(Effects::from_bits(bits));
            let mut g = f.clone();
            for _ in 0..10 {
                g.clone_from(&f);
                e.process(&mut g);
            }
            let n = 30;
            let start = std::time::Instant::now();
            for _ in 0..n {
                g.clone_from(&f);
                e.process(&mut g);
            }
            eprintln!(
                "{name}: {:.1} ms",
                start.elapsed().as_secs_f64() * 1e3 / n as f64
            );
        }
    }
}
