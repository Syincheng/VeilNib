use objc2::rc::Retained;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::{NSData, NSString};

pub struct Board;

impl Board {
    pub fn new() -> Self {
        Self
    }
    fn current(&self) -> Retained<NSPasteboard> {
        NSPasteboard::generalPasteboard()
    }
    pub fn copy(&self, text: &str) -> bool {
        let board = self.current();
        board.clearContents();
        let ok =
            board.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
        if ok {
            // Hints for compatible history managers. Third-party clipboard behavior is outside our control.
            board.setData_forType(
                Some(&NSData::new()),
                &NSString::from_str("org.nspasteboard.TransientType"),
            );
        }
        ok
    }
    pub fn image(&self) -> Option<Vec<u8>> {
        let board = self.current();
        for format in ["public.png", "public.jpeg", "public.tiff"] {
            if let Some(data) = board.dataForType(&NSString::from_str(format)) {
                return (data.length() as u64 <= privacy_document::raster::FILE_BYTES)
                    .then(|| data.to_vec());
            }
        }
        None
    }
    pub fn read(&self) -> Option<String> {
        self.current()
            .stringForType(unsafe { NSPasteboardTypeString })
            .map(|s| s.to_string())
    }
    pub fn has_text(&self) -> bool {
        self.current()
            .types()
            .is_some_and(|types| types.containsObject(unsafe { NSPasteboardTypeString }))
    }
}
