//! Media playback provider backed by Windows SMTC
//! (`GlobalSystemMediaTransportControlsSessionManager`).

use std::cell::{Cell, RefCell};

use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as MediaSessionManager;
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows_future::IAsyncOperation;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaSample {
    pub has_session: bool,
    pub playing: bool,
    pub paused: bool,
    pub title: String,
    pub artist: String,
}

thread_local! {
    static MEDIA_INIT: Cell<bool> = const { Cell::new(false) };
    static MEDIA_MANAGER: RefCell<Option<MediaSessionManager>> = const { RefCell::new(None) };
}

fn current_media_manager() -> Result<MediaSessionManager, String> {
    MEDIA_INIT.with(|initialized| {
        if !initialized.replace(true) {
            // SAFETY: initializes WinRT for the provider thread.
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        }
    });
    if let Some(manager) = MEDIA_MANAGER.with(|slot| slot.borrow().clone()) {
        return Ok(manager);
    }
    let operation: IAsyncOperation<MediaSessionManager> = MediaSessionManager::RequestAsync()
        .map_err(|error| format!("MediaSessionManager: {}", error.message()))?;
    let manager = operation
        .join()
        .map_err(|error| format!("MediaSessionManager join: {}", error.message()))?;
    MEDIA_MANAGER.with(|slot| *slot.borrow_mut() = Some(manager.clone()));
    Ok(manager)
}

pub struct MediaSampler;

impl MediaSampler {
    pub fn new() -> Self {
        Self
    }

    pub fn sample(&mut self) -> Result<MediaSample, String> {
        let manager = current_media_manager()?;
        let mut sample = MediaSample::default();
        let Ok(session) = manager.GetCurrentSession() else {
            return Ok(sample);
        };
        sample.has_session = true;
        // SMTC sessions can be partially readable (browsers often expose a
        // session before/without playback or media properties). A single
        // failing call must not turn the whole sample into an error and hide
        // an otherwise active media session from the Island: degrade each
        // field independently and keep `has_session = true`.
        match session.GetPlaybackInfo() {
            Ok(playback) => match playback.PlaybackStatus() {
                Ok(status) => {
                    sample.playing = status == PlaybackStatus::Playing;
                    sample.paused = status == PlaybackStatus::Paused;
                }
                Err(_) => {}
            },
            Err(_) => {}
        }
        if let Ok(operation) = session.TryGetMediaPropertiesAsync() {
            if let Ok(properties) = operation.join() {
                sample.title = properties
                    .Title()
                    .map(|text| text.to_string_lossy())
                    .unwrap_or_default();
                sample.artist = properties
                    .Artist()
                    .map(|text| text.to_string_lossy())
                    .unwrap_or_default();
            }
        }
        // Empty title/artist is kept as-is; `MediaGate` substitutes its
        // fallback title/detail and builds a stable session key from it.
        Ok(sample)
    }
}

impl Default for MediaSampler {
    fn default() -> Self {
        Self::new()
    }
}
