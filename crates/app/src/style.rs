use crate::icons::glyph;
use gpui::{App, Div, FontWeight, Hsla, div, prelude::*, px, rgb};
use gpui_component::{
    ActiveTheme, Icon,
    button::{Button, ButtonCustomVariant, ButtonVariants},
};
use privacy_redaction::SensitiveKind as Kind;

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub shell: Hsla,
    pub paper: Hsla,
    pub canvas: Hsla,
    pub track: Hsla,
    pub active: Hsla,
    pub ink: Hsla,
    pub muted: Hsla,
    pub line: Hsla,
    pub accent: Hsla,
    pub soft: Hsla,
    pub action: Hsla,
}

impl Palette {
    pub fn current(cx: &App) -> Self {
        let dark = cx.theme().is_dark();
        let pair = |a, b| rgb(if dark { b } else { a }).into();
        Self {
            dark,
            shell: pair(0xf4f5f7, 0x1b1d21),
            paper: pair(0xffffff, 0x24272c),
            canvas: pair(0xe9edef, 0x1f2226),
            track: pair(0xe5e8ec, 0x131519),
            active: pair(0xffffff, 0x3d424a),
            ink: pair(0x222a34, 0xeeeef1),
            muted: pair(0x67717f, 0xa6afb9),
            line: pair(0xe0e4e8, 0x373b41),
            accent: pair(0x226b60, 0x8ed4c1),
            soft: pair(0xe7f3ef, 0x243e39),
            action: pair(0x23776b, 0x277e71),
        }
    }

    pub fn heading(self, icon: &'static str, name: &'static str) -> Div {
        row()
            .gap(px(8.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(14.))
            .child(glyph(icon, 17., self.muted))
            .child(name)
    }

    pub fn bar(self) -> Div {
        row()
            .flex_shrink_0()
            .justify_between()
            .px(px(19.))
            .h(px(52.))
            .border_b_1()
            .border_color(self.line)
    }

    pub fn track(self) -> Div {
        row().p(px(3.)).gap(px(2.)).rounded(px(10.)).bg(self.track)
    }

    pub fn segment(
        self,
        cx: &App,
        id: &'static str,
        label: &'static str,
        icon: Option<&'static str>,
        selected: bool,
    ) -> Button {
        let color = if selected { self.ink } else { self.muted };
        let bg = if selected {
            self.active
        } else {
            gpui::transparent_black()
        };
        let style = ButtonCustomVariant::new(cx)
            .color(bg)
            .foreground(color)
            .hover(if selected {
                bg
            } else {
                self.active.opacity(0.45)
            })
            .active(self.active)
            .shadow(selected);
        let mut button = Button::new(id)
            .custom(style)
            .text_color(color)
            .label(label)
            .rounded(px(7.))
            .h(px(if icon.is_some() { 30. } else { 25. }))
            .px(px(if icon.is_some() { 15. } else { 11. }))
            .text_size(px(13.))
            .font_weight(if selected {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            });
        if let Some(name) = icon {
            button = button.icon(Icon::default().path(name).size(px(15.)))
        }
        button
    }

    pub fn badge(self, kind: Kind) -> Div {
        let (label, icon, fg, bg, night, shade) = match kind {
            Kind::Person => ("姓名", "person", 0x355fa0, 0xe9f0fb, 0xb1ccff, 0x2e405c),
            Kind::Org => ("机构", "office", 0x206b5b, 0xe3f3ed, 0x95dac7, 0x253f38),
            Kind::Phone => ("手机号", "phone", 0x70509c, 0xf0ebfa, 0xd1b9fb, 0x423556),
            Kind::Email => ("邮箱", "mail", 0x906022, 0xfaf0df, 0xf0cc91, 0x4a3c29),
            _ => (
                match kind {
                    Kind::Address => "地址",
                    Kind::Ip => "IP 地址",
                    Kind::Card => "银行卡",
                    Kind::IdCard => "身份证",
                    Kind::Secret => "密钥",
                    Kind::Account => "账号",
                    Kind::Url => "网址",
                    Kind::Date => "日期",
                    Kind::BusinessId => "业务编号",
                    _ => "自定义",
                },
                "tag",
                0x386477,
                0xe5f1f5,
                0x9bd1e5,
                0x2a424b,
            ),
        };
        let ink: Hsla = rgb(if self.dark { night } else { fg }).into();
        row()
            .h(px(23.))
            .px(px(8.))
            .gap(px(5.))
            .rounded(px(6.))
            .text_size(px(13.))
            .line_height(px(19.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(ink)
            .bg(rgb(if self.dark { shade } else { bg }))
            .child(glyph(icon, 14., ink))
            .child(label)
    }
}
pub fn row() -> Div {
    div().flex().flex_row().items_center()
}
