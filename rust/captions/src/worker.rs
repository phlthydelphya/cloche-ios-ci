//! A thread of its own for the [`Captioner`], so recognition never runs on an audio thread.
//!
//! Sound is handed over through a small bounded queue. When the recogniser falls behind, new
//! sound is dropped rather than queued without limit: captions lag a little, memory doesn't grow.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use zeroize::{Zeroize, Zeroizing};

use crate::captioner::{Captioner, Recognizer};
use crate::translate::Translator;

/// About two seconds of 10 ms chunks for a handful of speakers.
const QUEUE: usize = 1_024;

enum Msg {
    Audio {
        slot: String,
        pcm: Vec<i16>,
        rate: u32,
        channels: usize,
    },
    End(String),
    Text {
        slot: String,
        text: Zeroizing<String>,
        is_final: bool,
    },
    Clear,
    Translator(Option<Box<dyn Translator>>),
    Sync(SyncSender<()>),
    Stop,
}

impl Drop for Msg {
    fn drop(&mut self) {
        if let Msg::Audio { pcm, .. } = self {
            pcm.zeroize();
        }
    }
}

pub struct Worker<R: Recognizer + 'static> {
    tx: SyncSender<Msg>,
    shared: Arc<Mutex<Captioner<R>>>,
    /// The log's version after the last thing handled, so reading it never waits for the recogniser.
    version: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
    dropped: u64,
}

impl<R: Recognizer + 'static> Worker<R> {
    pub fn start(recognizer: R) -> Self {
        Self::start_with(Captioner::new(recognizer))
    }

    pub fn start_with(captioner: Captioner<R>) -> Self {
        let (tx, rx) = sync_channel(QUEUE);
        let shared = Arc::new(Mutex::new(captioner));
        let worker_shared = Arc::clone(&shared);
        let version = Arc::new(AtomicU64::new(0));
        let worker_version = Arc::clone(&version);
        let thread = std::thread::Builder::new()
            .name("captions".into())
            .spawn(move || run(rx, worker_shared, worker_version))
            .expect("start the captions thread");
        Self {
            tx,
            shared,
            version,
            thread: Some(thread),
            dropped: 0,
        }
    }

    /// Hands over decoded sound. Never blocks; returns false if it was dropped because the
    /// recogniser is behind.
    pub fn push(&mut self, slot: &str, pcm: &[i16], rate: u32, channels: usize) -> bool {
        let msg = Msg::Audio {
            slot: slot.to_owned(),
            pcm: pcm.to_vec(),
            rate,
            channels,
        };
        match self.tx.try_send(msg) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.dropped += 1;
                false
            }
        }
    }

    pub fn end(&self, slot: &str) {
        let _ = self.tx.send(Msg::End(slot.to_owned()));
    }

    /// Text from the platform recogniser, in order with the sound.
    pub fn platform_text(&self, slot: &str, text: &str, is_final: bool) {
        let _ = self.tx.send(Msg::Text {
            slot: slot.to_owned(),
            text: Zeroizing::new(text.to_owned()),
            is_final,
        });
    }

    /// Wipes captions and buffered sound, after anything already queued.
    pub fn clear(&self) {
        let _ = self.tx.send(Msg::Clear);
    }

    /// Starts, changes or (with `None`) stops translating, after anything already queued.
    pub fn set_translator(&self, translator: Option<Box<dyn Translator>>) {
        let _ = self.tx.send(Msg::Translator(translator));
    }

    /// Lines newer than `from`, as JSON (see [`crate::CaptionLog::to_json`]).
    pub fn json_since(&self, from: u64) -> Zeroizing<String> {
        self.lock().log().to_json(from)
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn take_failures(&self) -> u32 {
        self.lock().take_failures()
    }

    /// Runs `f` on the captioner directly (tests and the FFI's synchronous paths).
    pub fn with<T>(&self, f: impl FnOnce(&mut Captioner<R>) -> T) -> T {
        f(&mut self.lock())
    }

    /// Waits until everything sent so far has been handled.
    pub fn sync(&self) {
        let (done_tx, done_rx) = sync_channel::<()>(1);
        if self.tx.send(Msg::Sync(done_tx)).is_ok() {
            let _ = done_rx.recv();
        }
    }

    fn lock(&self) -> MutexGuard<'_, Captioner<R>> {
        self.shared.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl<R: Recognizer + 'static> Drop for Worker<R> {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.lock().reset();
    }
}

fn run<R: Recognizer>(
    rx: Receiver<Msg>,
    shared: Arc<Mutex<Captioner<R>>>,
    version: Arc<AtomicU64>,
) {
    while let Ok(mut msg) = rx.recv() {
        let mut c = shared.lock().unwrap_or_else(|p| p.into_inner());
        match &mut msg {
            Msg::Audio {
                slot,
                pcm,
                rate,
                channels,
            } => c.push(slot, pcm, *rate, *channels),
            Msg::End(slot) => c.end(slot),
            Msg::Text {
                slot,
                text,
                is_final,
            } => c.platform_text(slot, text, *is_final),
            Msg::Clear => c.clear(),
            Msg::Translator(t) => c.set_translator(t.take()),
            Msg::Sync(done) => {
                let _ = done.send(());
            }
            Msg::Stop => break,
        }
        version.store(c.log().version(), Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::captioner::tests::{speech_48k_stereo, Fake};

    #[test]
    fn captions_arrive_off_thread() {
        let mut w = Worker::start(Fake {
            calls: 0,
            fail: false,
        });
        for chunk in speech_48k_stereo(1.0, 1.5).chunks(960) {
            assert!(w.push("audio-1", chunk, 48_000, 2));
        }
        w.sync();
        let json = w.json_since(0);
        assert!(json.contains("\"slot\":\"audio-1\""), "{}", &*json);
        assert!(json.contains("\"final\":true"));
        assert_eq!(w.dropped(), 0);
    }

    #[test]
    fn clear_and_drop_wipe_everything() {
        let mut w = Worker::start(Fake {
            calls: 0,
            fail: false,
        });
        for chunk in speech_48k_stereo(1.0, 1.5).chunks(960) {
            w.push("audio-1", chunk, 48_000, 2);
        }
        w.platform_text("me", "hello", true);
        w.sync();
        assert!(w.with(|c| c.log().lines().len()) >= 2);
        w.clear();
        w.sync();
        assert_eq!(w.with(|c| c.log().lines().len()), 0);
    }

    struct Slow;
    impl Recognizer for Slow {
        fn transcribe(&mut self, _pcm: &[f32]) -> Result<String, crate::Error> {
            std::thread::sleep(std::time::Duration::from_millis(200));
            Ok("x".into())
        }
    }

    #[test]
    fn a_slow_recogniser_drops_sound_instead_of_growing() {
        let mut w = Worker::start(Slow);
        let audio = speech_48k_stereo(0.2, 30.0);
        let mut sent = 0;
        for chunk in audio.chunks(960) {
            if w.push("audio-1", chunk, 48_000, 2) {
                sent += 1;
            }
        }
        assert!(w.dropped() > 0, "sent {sent}");
        assert!(sent <= QUEUE + 64);
    }

    /// Says when it starts, then waits to be let go.
    struct Held(SyncSender<()>, Receiver<()>);
    impl Recognizer for Held {
        fn transcribe(&mut self, _pcm: &[f32]) -> Result<String, crate::Error> {
            let _ = self.0.send(());
            let _ = self.1.recv();
            Ok("x".into())
        }
    }

    /// The app polls the version between taking sound from the call, so waiting here loses sound.
    #[test]
    fn the_version_never_waits_for_the_recogniser() {
        let (started_tx, started) = sync_channel(64);
        let (release, held) = sync_channel::<()>(0);
        let mut w = Worker::start(Held(started_tx, held));
        for chunk in speech_48k_stereo(1.0, 1.5).chunks(960) {
            w.push("audio-1", chunk, 48_000, 2);
        }
        started.recv().unwrap();
        std::thread::scope(|s| {
            let (tx, rx) = sync_channel(1);
            let w = &w;
            s.spawn(move || tx.send(w.version()));
            let polled = rx.recv_timeout(std::time::Duration::from_secs(2));
            drop(release);
            assert_eq!(polled, Ok(0));
        });
        w.sync();
        assert!(w.version() > 0);
    }

    #[test]
    fn translation_is_set_in_order_with_the_lines() {
        use crate::translate::tests::Tag;
        let w = Worker::start(crate::Silent);
        w.platform_text("r0a", "before", true);
        w.set_translator(Some(Box::new(Tag("en-es"))));
        w.platform_text("r0a", "after", true);
        w.sync();
        let json = w.json_since(0);
        assert!(json.contains("[en-es] after"), "{}", &*json);
        assert!(!json.contains("[en-es] before"));
        w.set_translator(None);
        w.sync();
        assert!(!w.json_since(0).contains("en-es"));
        assert!(!w.with(|c| c.translating()));
    }
}
