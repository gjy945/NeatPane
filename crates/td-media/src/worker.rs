//! Media worker and command/event contract.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use thiserror::Error;

/// Errors raised by the media worker or its backend.
#[derive(Debug, Error)]
pub enum MediaError {
    /// libmpv could not be loaded.
    #[error("libmpv is unavailable: {0}")]
    BackendUnavailable(String),
    /// An mpv command returned a negative status.
    #[error("the mpv command failed with code {0}")]
    Command(i32),
    /// The worker thread is no longer running.
    #[error("the media worker stopped")]
    WorkerStopped,
    /// A path or property value contains an interior NUL byte.
    #[error("the value contains an interior NUL byte")]
    InvalidValue,
    /// The worker thread could not be created.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Commands accepted by the media worker.
#[derive(Debug, Clone, PartialEq)]
pub enum MediaCommand {
    /// Load a video or image into the player.
    Load(PathBuf),
    /// Pause or resume playback.
    Pause(bool),
    /// Stop playback and release the media session.
    Stop,
    /// Set volume in the `[0, 1]` range.
    SetVolume(f32),
    /// Mute or unmute audio.
    SetMuted(bool),
    /// Stop the worker and release libmpv.
    Shutdown,
}

/// Events emitted by the media worker.
#[derive(Debug, Clone, PartialEq)]
pub enum MediaEvent {
    /// The requested media finished loading.
    Loaded(PathBuf),
    /// The pause state changed.
    Paused(bool),
    /// Playback stopped.
    Stopped,
    /// The volume was applied.
    Volume(f32),
    /// The mute state was applied.
    Muted(bool),
    /// A command failed.
    Error(String),
}

/// The operations the worker needs from a media backend.
///
/// `MpvBackend` is the production implementation; tests use recording fakes.
pub trait MediaBackend: Send {
    /// Loads a media file.
    fn load(&mut self, path: &Path) -> Result<(), MediaError>;
    /// Pauses or resumes playback.
    fn pause(&mut self, paused: bool);
    /// Stops playback.
    fn stop(&mut self) -> Result<(), MediaError>;
    /// Sets volume in `[0, 1]`.
    fn set_volume(&mut self, volume: f32);
    /// Mutes or unmutes audio.
    fn set_muted(&mut self, muted: bool);
}

/// Handle used by the application to talk to the media worker.
pub struct MediaEngine {
    commands: Sender<MediaCommand>,
    events: Receiver<MediaEvent>,
    join: Option<JoinHandle<()>>,
}

impl MediaEngine {
    /// Loads libmpv and starts the worker thread.
    pub fn spawn() -> Result<Self, MediaError> {
        let backend = crate::MpvBackend::open()?;
        Self::spawn_with(backend)
    }

    /// Starts the worker with a custom backend.
    pub fn spawn_with(backend: impl MediaBackend + 'static) -> Result<Self, MediaError> {
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("neatpane-media".into())
            .spawn(move || worker_loop(command_rx, event_tx, Box::new(backend)))?;
        Ok(Self {
            commands: command_tx,
            events: event_rx,
            join: Some(join),
        })
    }

    /// Sends a command to the worker.
    pub fn send(&self, command: MediaCommand) -> Result<(), MediaError> {
        self.commands
            .send(command)
            .map_err(|_| MediaError::WorkerStopped)
    }

    /// Loads media on the worker.
    pub fn load(&self, path: impl Into<PathBuf>) -> Result<(), MediaError> {
        self.send(MediaCommand::Load(path.into()))
    }

    /// Pauses or resumes playback.
    pub fn pause(&self, paused: bool) -> Result<(), MediaError> {
        self.send(MediaCommand::Pause(paused))
    }

    /// Stops playback.
    pub fn stop(&self) -> Result<(), MediaError> {
        self.send(MediaCommand::Stop)
    }

    /// Sets volume in `[0, 1]`.
    pub fn set_volume(&self, volume: f32) -> Result<(), MediaError> {
        self.send(MediaCommand::SetVolume(volume.clamp(0.0, 1.0)))
    }

    /// Mutes or unmutes audio.
    pub fn set_muted(&self, muted: bool) -> Result<(), MediaError> {
        self.send(MediaCommand::SetMuted(muted))
    }

    /// Waits up to `timeout` for the next event.
    #[must_use]
    pub fn recv_event_timeout(&self, timeout: Duration) -> Option<MediaEvent> {
        self.events.recv_timeout(timeout).ok()
    }

    /// Stops the worker and waits for it to release its backend.
    pub fn shutdown(&mut self) {
        let _ = self.commands.send(MediaCommand::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for MediaEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker_loop(
    commands: Receiver<MediaCommand>,
    events: Sender<MediaEvent>,
    mut backend: Box<dyn MediaBackend>,
) {
    while let Ok(command) = commands.recv() {
        match command {
            MediaCommand::Load(path) => match backend.load(&path) {
                Ok(()) => {
                    let _ = events.send(MediaEvent::Loaded(path));
                }
                Err(error) => {
                    let _ = events.send(MediaEvent::Error(error.to_string()));
                }
            },
            MediaCommand::Pause(paused) => {
                backend.pause(paused);
                let _ = events.send(MediaEvent::Paused(paused));
            }
            MediaCommand::Stop => match backend.stop() {
                Ok(()) => {
                    let _ = events.send(MediaEvent::Stopped);
                }
                Err(error) => {
                    let _ = events.send(MediaEvent::Error(error.to_string()));
                }
            },
            MediaCommand::SetVolume(volume) => {
                backend.set_volume(volume);
                let _ = events.send(MediaEvent::Volume(volume));
            }
            MediaCommand::SetMuted(muted) => {
                backend.set_muted(muted);
                let _ = events.send(MediaEvent::Muted(muted));
            }
            MediaCommand::Shutdown => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Clone, Default)]
    struct RecordingBackend {
        log: Arc<Mutex<Vec<String>>>,
    }

    impl MediaBackend for RecordingBackend {
        fn load(&mut self, path: &Path) -> Result<(), MediaError> {
            self.log
                .lock()
                .expect("recording lock")
                .push(format!("load:{}", path.display()));
            Ok(())
        }

        fn pause(&mut self, paused: bool) {
            self.log
                .lock()
                .expect("recording lock")
                .push(format!("pause:{paused}"));
        }

        fn stop(&mut self) -> Result<(), MediaError> {
            self.log.lock().expect("recording lock").push("stop".into());
            Ok(())
        }

        fn set_volume(&mut self, volume: f32) {
            self.log
                .lock()
                .expect("recording lock")
                .push(format!("volume:{volume:.2}"));
        }

        fn set_muted(&mut self, muted: bool) {
            self.log
                .lock()
                .expect("recording lock")
                .push(format!("muted:{muted}"));
        }
    }

    #[test]
    fn worker_processes_commands_in_order() {
        let backend = RecordingBackend::default();
        let log = backend.log.clone();
        let mut engine = MediaEngine::spawn_with(backend).expect("spawn worker");

        engine.load("clip.mp4").expect("load");
        assert_eq!(
            engine.recv_event_timeout(Duration::from_secs(1)),
            Some(MediaEvent::Loaded(PathBuf::from("clip.mp4")))
        );

        engine.set_volume(0.75).expect("volume");
        engine.pause(true).expect("pause");
        engine.set_muted(true).expect("mute");
        engine.stop().expect("stop");
        assert_eq!(
            engine.recv_event_timeout(Duration::from_secs(1)),
            Some(MediaEvent::Volume(0.75))
        );

        engine.shutdown();
        let log = log.lock().expect("recording lock");
        assert_eq!(
            &*log,
            &[
                "load:clip.mp4",
                "volume:0.75",
                "pause:true",
                "muted:true",
                "stop"
            ]
        );
    }

    #[test]
    fn volume_is_clamped_before_reaching_the_backend() {
        let backend = RecordingBackend::default();
        let log = backend.log.clone();
        let mut engine = MediaEngine::spawn_with(backend).expect("spawn worker");
        engine.set_volume(3.0).expect("volume");
        engine.shutdown();
        assert_eq!(
            log.lock().expect("recording lock").as_slice(),
            &["volume:1.00"]
        );
    }
}
