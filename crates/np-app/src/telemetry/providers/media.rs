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
        let playback = session
            .GetPlaybackInfo()
            .map_err(|error| format!("GetPlaybackInfo: {}", error.message()))?;
        let status = playback
            .PlaybackStatus()
            .map_err(|error| format!("PlaybackStatus: {}", error.message()))?;
        sample.playing = status == PlaybackStatus::Playing;
        sample.paused = status == PlaybackStatus::Paused;
        let properties = session
            .TryGetMediaPropertiesAsync()
            .map_err(|error| format!("TryGetMediaPropertiesAsync: {}", error.message()))?
            .join()
            .map_err(|error| format!("MediaProperties join: {}", error.message()))?;
        sample.title = properties
            .Title()
            .map(|text| text.to_string_lossy())
            .unwrap_or_default();
        sample.artist = properties
            .Artist()
            .map(|text| text.to_string_lossy())
            .unwrap_or_default();
        Ok(sample)
    }
}

impl Default for MediaSampler {
    fn default() -> Self {
        Self::new()
    }
}
