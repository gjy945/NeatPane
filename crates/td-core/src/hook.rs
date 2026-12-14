//! Versioned shared-memory protocol between NeatPane and the taskbar hook.
//!
//! The mapping contains one fixed-size [`HookState`]. The application writes a
//! new state, bumps `generation`, and signals [`HOOK_UPDATE_EVENT`]; the hook
//! reads and validates the state before applying it. Pointers never cross the
//! boundary.

use thiserror::Error;

/// `"NPHK"`, stored little-endian at offset 0.
pub const HOOK_MAGIC: u32 = 0x4B48_504E;
/// Current protocol version.
pub const HOOK_PROTOCOL_VERSION: u32 = 1;
/// Size of the shared-memory mapping and of an encoded state.
pub const HOOK_STATE_LEN: usize = 64;
/// Named mapping used by both processes.
pub const HOOK_MAPPING_NAME: &str = "Local\\NeatPane.TaskbarHook.State.v1";
/// Named auto-reset event signaled after the application writes a state.
pub const HOOK_UPDATE_EVENT: &str = "Local\\NeatPane.TaskbarHook.Update.v1";
/// Named auto-reset event signaled by the hook after it applied a state.
pub const HOOK_ACK_EVENT: &str = "Local\\NeatPane.TaskbarHook.Ack.v1";

const CHECKSUM_OFFSET: usize = 24;
const CHECKSUM_LEN: usize = 4;
const CHECKSUM_INPUT: usize = CHECKSUM_OFFSET;
const FNV_OFFSET: u32 = 2_166_136_261;
const FNV_PRIME: u32 = 16_777_619;

/// Taskbar appearance styles understood by the hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TaskbarStyle {
    /// Leave Explorer's own appearance alone.
    #[default]
    System = 0,
    /// Force the light taskbar.
    Light = 1,
    /// Force the dark taskbar.
    Dark = 2,
    /// Translucent glass tint.
    Glass = 3,
    /// Acrylic blur behind the taskbar.
    Acrylic = 4,
}

impl TaskbarStyle {
    /// Every style, in UI order.
    pub const ALL: [Self; 5] = [
        Self::System,
        Self::Light,
        Self::Dark,
        Self::Glass,
        Self::Acrylic,
    ];

    /// Stable key used by settings files.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Glass => "glass",
            Self::Acrylic => "acrylic",
        }
    }

    fn from_byte(value: u8) -> Result<Self, HookError> {
        match value {
            0 => Ok(Self::System),
            1 => Ok(Self::Light),
            2 => Ok(Self::Dark),
            3 => Ok(Self::Glass),
            4 => Ok(Self::Acrylic),
            other => Err(HookError::InvalidStyle(other)),
        }
    }
}

/// Appearance requested for every taskbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskbarAppearance {
    /// Whether the hook should override Explorer at all.
    pub enabled: bool,
    /// Base style.
    pub style: TaskbarStyle,
    /// Tint as `0xAARRGGBB`.
    pub tint: u32,
    /// Tint strength in `[0, 100]`.
    pub opacity: u8,
    /// Corner radius in DIPs, clamped to `[0, 24]`.
    pub corner_radius: u8,
}

impl Default for TaskbarAppearance {
    fn default() -> Self {
        Self {
            enabled: false,
            style: TaskbarStyle::System,
            tint: 0,
            opacity: 100,
            corner_radius: 0,
        }
    }
}

impl TaskbarAppearance {
    /// Creates an appearance with the numeric fields clamped.
    #[must_use]
    pub fn new(
        enabled: bool,
        style: TaskbarStyle,
        tint: u32,
        opacity: u8,
        corner_radius: u8,
    ) -> Self {
        Self {
            enabled,
            style,
            tint,
            opacity: opacity.min(100),
            corner_radius: corner_radius.min(24),
        }
    }
}

/// One state written by the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HookState {
    /// Monotonic write counter; the hook ignores an older value.
    pub generation: u64,
    /// Requested appearance.
    pub appearance: TaskbarAppearance,
}

impl HookState {
    /// Encodes the state into a fixed 64-byte mapping.
    #[must_use]
    pub fn encode(&self) -> [u8; HOOK_STATE_LEN] {
        let mut bytes = [0u8; HOOK_STATE_LEN];
        bytes[0..4].copy_from_slice(&HOOK_MAGIC.to_le_bytes());
        bytes[4..8].copy_from_slice(&HOOK_PROTOCOL_VERSION.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.generation.to_le_bytes());
        bytes[16] = u8::from(self.appearance.enabled);
        bytes[17] = self.appearance.style as u8;
        bytes[18] = self.appearance.opacity.min(100);
        bytes[19] = self.appearance.corner_radius.min(24);
        bytes[20..24].copy_from_slice(&self.appearance.tint.to_le_bytes());
        let checksum = checksum(&bytes[..CHECKSUM_INPUT]);
        bytes[CHECKSUM_OFFSET..CHECKSUM_OFFSET + CHECKSUM_LEN]
            .copy_from_slice(&checksum.to_le_bytes());
        bytes
    }

    /// Decodes and validates a mapping.
    pub fn decode(bytes: &[u8]) -> Result<Self, HookError> {
        if bytes.len() != HOOK_STATE_LEN {
            return Err(HookError::InvalidLength(bytes.len()));
        }
        let magic = u32::from_le_bytes(bytes[0..4].try_into().expect("four bytes"));
        if magic != HOOK_MAGIC {
            return Err(HookError::InvalidMagic(magic));
        }
        let version = u32::from_le_bytes(bytes[4..8].try_into().expect("four bytes"));
        if version != HOOK_PROTOCOL_VERSION {
            return Err(HookError::UnsupportedVersion(version));
        }
        let expected = u32::from_le_bytes(
            bytes[CHECKSUM_OFFSET..CHECKSUM_OFFSET + CHECKSUM_LEN]
                .try_into()
                .expect("four bytes"),
        );
        if expected != checksum(&bytes[..CHECKSUM_INPUT]) {
            return Err(HookError::Checksum);
        }

        Ok(Self {
            generation: u64::from_le_bytes(bytes[8..16].try_into().expect("eight bytes")),
            appearance: TaskbarAppearance {
                enabled: bytes[16] != 0,
                style: TaskbarStyle::from_byte(bytes[17])?,
                opacity: bytes[18].min(100),
                corner_radius: bytes[19].min(24),
                tint: u32::from_le_bytes(bytes[20..24].try_into().expect("four bytes")),
            },
        })
    }
}

/// Errors returned when a mapping cannot be trusted.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HookError {
    /// Wrong mapping size.
    #[error("invalid hook state length: {0} bytes")]
    InvalidLength(usize),
    /// The mapping was not written by NeatPane.
    #[error("invalid hook magic: {0:#010x}")]
    InvalidMagic(u32),
    /// The writer uses a different protocol version.
    #[error("unsupported hook protocol version: {0}")]
    UnsupportedVersion(u32),
    /// The mapping is torn or corrupted.
    #[error("hook state checksum mismatch")]
    Checksum,
    /// The style byte is unknown.
    #[error("unknown taskbar style: {0}")]
    InvalidStyle(u8),
}

fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(FNV_OFFSET, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(FNV_PRIME)
    })
}

#[cfg(test)]
mod tests {
    use super::{
        checksum, HookState, TaskbarAppearance, TaskbarStyle, HOOK_MAGIC, HOOK_PROTOCOL_VERSION,
        HOOK_STATE_LEN,
    };

    fn state() -> HookState {
        HookState {
            generation: 42,
            appearance: TaskbarAppearance::new(true, TaskbarStyle::Acrylic, 0xCC20_2020, 80, 12),
        }
    }

    #[test]
    fn round_trips_and_clamps_numeric_fields() {
        let encoded = state().encode();
        assert_eq!(encoded.len(), HOOK_STATE_LEN);
        assert_eq!(HookState::decode(&encoded), Ok(state()));

        let clamped = TaskbarAppearance::new(true, TaskbarStyle::Glass, 0, 250, 200);
        assert_eq!(clamped.opacity, 100);
        assert_eq!(clamped.corner_radius, 24);
    }

    #[test]
    fn rejects_short_mappings_and_bad_magic() {
        assert!(HookState::decode(&[0u8; 8]).is_err());

        let mut encoded = state().encode();
        encoded[0..4].copy_from_slice(&0u32.to_le_bytes());
        assert!(matches!(
            HookState::decode(&encoded),
            Err(super::HookError::InvalidMagic(0))
        ));
    }

    #[test]
    fn rejects_other_versions_and_corruption() {
        let mut encoded = state().encode();
        encoded[4..8].copy_from_slice(&(HOOK_PROTOCOL_VERSION + 1).to_le_bytes());
        assert!(HookState::decode(&encoded).is_err());

        let mut encoded = state().encode();
        encoded[18] = 33;
        assert!(matches!(
            HookState::decode(&encoded),
            Err(super::HookError::Checksum)
        ));
    }

    #[test]
    fn checksum_depends_on_every_header_byte() {
        let base = checksum(&[0u8; 24]);
        let mut changed = [0u8; 24];
        changed[23] = 1;
        assert_ne!(base, checksum(&changed));
        assert_eq!(HOOK_MAGIC, u32::from_le_bytes(*b"NPHK"));
    }
}
