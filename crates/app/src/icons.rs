//! Original monochrome toolbar glyphs. No filesystem, icon font or network dependency.
use gpui::{AssetSource, Hsla, SharedString, Svg, px, svg};
use std::borrow::Cow;

pub struct Glyphs;
impl AssetSource for Glyphs {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let d = match path {
            "text" => "M4 5h16M4 10h11M4 15h16M4 20h8",
            "image" => {
                "M6 4h12q3 0 3 3v10q0 3-3 3H6q-3 0-3-3V7q0-3 3-3ZM3.5 17l5-5 4 4 3-3 5 5M16 8a1 1 0 1 0 0 2 1 1 0 0 0 0-2"
            }
            "note" => "M14 3H6q-2 0-2 2v14q0 2 2 2h12q2 0 2-2V9L14 3ZM14 3v6h6M8 12h8M8 16h5",
            "lock" => {
                "M7 10V7a5 5 0 0 1 10 0v3M6 10h12q2 0 2 2v7q0 2-2 2H6q-2 0-2-2v-7q0-2 2-2ZM12 14v3"
            }
            "shield" => {
                "M12 2.5C9 4.8 6.4 5 3.8 5.5V11c0 5.4 3.5 8.3 8.2 10.7 4.7-2.4 8.2-5.3 8.2-10.7V5.5C17.6 5 15 4.8 12 2.5ZM8.2 11.8l2.6 2.7 5.3-5.3"
            }
            "scan" => {
                "M3 8V5q0-2 2-2h3 M16 3h3q2 0 2 2v3 M21 16v3q0 2-2 2h-3 M8 21H5q-2 0-2-2v-3 M3 12h18"
            }
            "person" => "M12 3a4 4 0 1 1-.001 8A4 4 0 0 1 12 3ZM4 21v-1q0-5 8-5t8 5v1",
            "phone" => "M8 2.5h8q2 0 2 2v15q0 2-2 2H8q-2 0-2-2v-15q0-2 2-2ZM11 18h2",
            "office" => "M2 21h20M5 21V4q0-1 1-1h9q1 0 1 1v17M16 10h4v11M9 7h3M9 11h3M9 15h3",
            "mail" => "M5 5h14q2 0 2 2v10q0 2-2 2H5q-2 0-2-2V7q0-2 2-2ZM3 7l9 7 9-7",
            "reset" => "M4 5v5h5M4 10a8 8 0 1 1 .8 7",
            "check" => "M4 12l5 5L20 6",
            "cross" => "M6 6l12 12M18 6 6 18",
            "eye" => "M2 12q10-16 20 0-10 16-20 0ZM12 9a3 3 0 1 1-.001 6A3 3 0 0 1 12 9Z",
            "tag" => "M3 4v8l9 9 9-9-9-9H4q-1 0-1 1ZM8 8h.1",
            "pdf" => "M14 3H6q-2 0-2 2v14q0 2 2 2h12q2 0 2-2V9L14 3ZM14 3v6h6M7.5 13h9M7.5 17H13",
            "cpu" => {
                "M6 5h12q1 0 1 1v12q0 1-1 1H6q-1 0-1-1V6q0-1 1-1ZM9 9h6v6H9zM9 2v3M15 2v3M9 19v3M15 19v3M2 9h3M2 15h3M19 9h3M19 15h3"
            }
            "tune" => {
                "M4 6h3m4 0h9M4 12h10m4 0h2M4 18h3m4 0h9M11 6a2 2 0 1 1-4 0 2 2 0 1 1 4 0M18 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0M11 18a2 2 0 1 1-4 0 2 2 0 1 1 4 0"
            }
            "gear" => {
                "M10 2h4l.8 2.8 1.9.8 2.6-1 2 3.5-2 2v3.6l2 2-2 3.5-2.8-1-1.8 1L14 22h-4l-.8-2.8-1.9-.8-2.6 1-2-3.5 2-2v-3.6l-2-2 2-3.5 2.8 1 1.8-1ZM15.5 12a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0"
            }
            "sidebar" => "M5 4h14q2 0 2 2v12q0 2-2 2H5q-2 0-2-2V6q0-2 2-2ZM9 4v16",
            "clear" => "M3 6h18M9 6V3h6v3M5 6l1 13q0 2 2 2h8q2 0 2-2l1-13M10 10v7m4-7v7",
            "copy" => {
                "M9 8h10q2 0 2 2v9q0 2-2 2H9q-2 0-2-2v-9q0-2 2-2ZM16 5q0-2-2-2H5q-2 0-2 2v9q0 2 2 2"
            }
            "export" => "M12 15V3m-5 5 5-5 5 5M4 12v7q0 2 2 2h12q2 0 2-2v-7",
            "paste" => {
                "M8 5H6q-2 0-2 2v12q0 2 2 2h12q2 0 2-2V7q0-2-2-2h-2M9 3h6q1 0 1 1v2q0 1-1 1H9Q8 7 8 6V4q0-1 1-1ZM8 12h8M8 16h5"
            }
            "edit" => "M16 4q2-2 4 0t0 4L8 20l-5 1 1-5ZM14 6l4 4",
            "folder" => "M3 7q0-2 2-2h5l2 3h7q2 0 2 2v8q0 2-2 2H5q-2 0-2-2Z",
            "list" => "M4 5h.1M4 12h.1M4 19h.1M8 5h12M8 12h12M8 19h12",
            "down" => "M5 9l7 7 7-7",
            "next" => "M9 5l7 7-7 7",
            "back" => "M15 5l-7 7 7 7",
            "add" => "M5 12h14M12 5v14",
            "minus" => "M5 12h14",
            "info" => "M21.5 12a9.5 9.5 0 1 1-19 0 9.5 9.5 0 1 1 19 0M12 11v5M12 7.5v.1",
            "download" => "M12 3v12m-5-5 5 5 5-5M4 16v3q0 2 2 2h12q2 0 2-2v-3",
            "redo" => "M20 5v5h-5M20 10a8 8 0 1 0-.8 7",
            "hand" => {
                "M6 12V6a1.5 1.5 0 0 1 3 0v5-7a1.5 1.5 0 1 1 3 0v7-6a1.5 1.5 0 0 1 3 0v6-4a1.5 1.5 0 0 1 3 0v7q0 7-6 7H9q-2 0-4-3l-3-5q-1-3 2-2l2 2"
            }
            "fit" => "M3 9V4h5m8 0h5v5M3 15v5h5m8 0h5v-5M8 9h8v6H8z",
            "key" => "M13 11a5 5 0 1 0-2-2L3 17v4h4v-3h3v-3Z",
            _ => return Ok(None),
        };
        let xml = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="{d}" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
        );
        Ok(Some(Cow::Owned(xml.into_bytes())))
    }
    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

pub fn glyph(path: &'static str, size: f32, color: Hsla) -> Svg {
    use gpui::Styled;
    svg()
        .path(path)
        .size(px(size))
        .text_color(color)
        .flex_shrink_0()
}
