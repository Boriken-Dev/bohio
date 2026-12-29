//! The numbers of messages and pseudo-encodings.

pub(crate) mod from_server {
    pub(crate) const FRAMEBUFFER_UPDATE: u8 = 0;
    pub(crate) const COLOUR_MAP: u8 = 1;
    pub(crate) const BELL: u8 = 2;
    pub(crate) const CUT_TEXT: u8 = 3;
    pub(crate) const END_OF_CONTINUOUS_UPDATES: u8 = 150;
    pub(crate) const FENCE: u8 = 248;
    pub(crate) const POWER: u8 = 250;
    pub(crate) const QEMU: u8 = 255;
}

pub(crate) mod from_client {
    pub(crate) const SET_PIXEL_FORMAT: u8 = 0;
    pub(crate) const SET_ENCODINGS: u8 = 2;
    pub(crate) const UPDATE_REQUEST: u8 = 3;
    pub(crate) const KEY: u8 = 4;
    pub(crate) const POINTER: u8 = 5;
    pub(crate) const CUT_TEXT: u8 = 6;
    pub(crate) const CONTINUOUS_UPDATES: u8 = 150;
    pub(crate) const FENCE: u8 = 248;
    pub(crate) const POWER: u8 = 250;
    pub(crate) const SET_DESKTOP_SIZE: u8 = 251;
    pub(crate) const QEMU: u8 = 255;
}

/// The kinds of QEMU's messages, the same in both directions.
pub(crate) mod qemu {
    pub(crate) const KEY: u8 = 0;
    pub(crate) const SOUND: u8 = 1;
}

pub(crate) mod pseudo {
    pub(crate) const OPEN_H264: i32 = 50;
    /// The best JPEG quality; the worst is nine less.
    pub(crate) const QUALITY_BEST: i32 = -23;
    /// The strongest compression; the weakest is nine less.
    pub(crate) const COMPRESSION_BEST: i32 = -247;
    pub(crate) const DESKTOP_SIZE: i32 = -223;
    pub(crate) const LAST_RECT: i32 = -224;
    pub(crate) const CURSOR: i32 = -239;
    pub(crate) const CURSOR_TWO_COLOURS: i32 = -240;
    pub(crate) const CURSOR_WITH_ALPHA: i32 = -314;
    pub(crate) const POINTER_MOTION: i32 = -257;
    pub(crate) const KEYCODES: i32 = -258;
    pub(crate) const SOUND: i32 = -259;
    pub(crate) const LAMPS: i32 = -261;
    pub(crate) const VMWARE_LAMPS: i32 = 0x574d_5668;
    pub(crate) const DESKTOP_NAME: i32 = -307;
    pub(crate) const EXTENDED_DESKTOP_SIZE: i32 = -308;
    pub(crate) const POWER: i32 = -309;
    pub(crate) const FENCE: i32 = -312;
    pub(crate) const CONTINUOUS_UPDATES: i32 = -313;
    pub(crate) const EXTRA_BUTTONS: i32 = -316;
    pub(crate) const TIGHT_WITHOUT_ZLIB: i32 = -317;
    pub(crate) const CLIPBOARD_AVAILABLE: i32 = -318;
    pub(crate) const EXTENDED_CLIPBOARD: i32 = 0xc0a1_e5ce_u32 as i32;
}
