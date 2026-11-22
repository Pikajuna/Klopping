/// Shared-memory IPC contract between `klopping-hook.dll` (injected into an opt-in
/// exclusive-fullscreen DX11/DX12 game) and `klopping-capture` (`hook_receiver`).

pub const KLOPPING_HOOK_MAGIC: u32 = 0x4B4C_4F50; // "KLOP"
pub const KLOPPING_HOOK_VERSION: u32 = 1;

pub const OVERLAY_FLAG_ACTIVE: u32 = 1 << 0;
pub const OVERLAY_FLAG_TOAST_VISIBLE: u32 = 1 << 1;
pub const OVERLAY_FLAG_SHUTDOWN: u32 = 1 << 2;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KloppingHookHeader {
    pub magic: u32,
    pub version: u32,
    pub pid: u32,
    pub width: u32,
    pub height: u32,
    /// DXGI_FORMAT numeric value (e.g. 87 = DXGI_FORMAT_B8G8R8A8_UNORM)
    pub dxgi_format: u32,
    /// Monotonically incremented by the hook DLL after each backbuffer copy
    pub frame_counter: u64,
    /// Shared DXGI legacy/NT texture handle value duplicated or opened by receiver
    pub shared_handle: u64,
    /// Bitflags controlling native swapchain overlay rendering
    pub overlay_flags: u32,
    pub toast_len: u32,
    pub toast_text: [u8; 96],
}

impl Default for KloppingHookHeader {
    fn default() -> Self {
        Self {
            magic: KLOPPING_HOOK_MAGIC,
            version: KLOPPING_HOOK_VERSION,
            pid: 0,
            width: 0,
            height: 0,
            dxgi_format: 87,
            frame_counter: 0,
            shared_handle: 0,
            overlay_flags: OVERLAY_FLAG_ACTIVE,
            toast_len: 0,
            toast_text: [0u8; 96],
        }
    }
}

impl KloppingHookHeader {
    pub fn shm_name_for_pid(pid: u32) -> String {
        format!("Local\\KloppingHookShm_{pid}")
    }

    pub fn event_name_for_pid(pid: u32) -> String {
        format!("Local\\KloppingHookEvt_{pid}")
    }

    pub fn set_toast(&mut self, msg: &str) {
        let bytes = msg.as_bytes();
        let len = bytes.len().min(self.toast_text.len());
        self.toast_text[..len].copy_from_slice(&bytes[..len]);
        if len < self.toast_text.len() {
            self.toast_text[len..].fill(0);
        }
        self.toast_len = len as u32;
        self.overlay_flags |= OVERLAY_FLAG_TOAST_VISIBLE;
    }

    pub fn toast_str(&self) -> &str {
        let len = (self.toast_len as usize).min(self.toast_text.len());
        std::str::from_utf8(&self.toast_text[..len]).unwrap_or("")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_layout_and_toast_roundtrip() {
        let mut h = KloppingHookHeader::default();
        assert_eq!(h.magic, KLOPPING_HOOK_MAGIC);
        h.set_toast("Clip Saved · 30s");
        assert_eq!(h.toast_str(), "Clip Saved · 30s");
        assert_ne!(h.overlay_flags & OVERLAY_FLAG_TOAST_VISIBLE, 0);
        assert!(std::mem::size_of::<KloppingHookHeader>() >= 128);
    }
}
