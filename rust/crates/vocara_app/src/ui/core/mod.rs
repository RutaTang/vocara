//! The shared UI layer: theme, icons and widgets every screen uses (port of
//! `client/lib/ui/core`).

pub mod icons;
pub mod material_icons;
pub mod motion;
pub mod scale_factor;
pub mod system_font;
pub mod text;
pub mod theme;
pub mod widgets;

/// A text widget as the Dart app's `Text` laid it out: every screen and
/// dialog sat under a `Material`, whose default text style was forui's
/// `bodyMedium`, and `toApproximateMaterialTheme()` gives every text theme
/// slot `height: 1`. So a line is the font size tall, rounded to a whole
/// pixel as SkParagraph rounded it (see [`text`](mod@text)'s module docs),
/// unless the Dart style set its own `height` (which the port sets with
/// `.line_height`); iced's own default is 1.3. It wraps at words and breaks
/// a word longer than its line inside it, as SkParagraph did: iced's wraps
/// at words only, so a pasted URL in a note, a lyric or a technique's text
/// ran on past its card and its panel. A name it quotes reads as it does
/// alone ([`text::with_names_isolated`]).
pub fn text<'a, Theme, Renderer>(
    content: impl text::IntoFragment<'a>,
) -> text::Text<'a, Theme, Renderer>
where
    Theme: text::Catalog + 'a,
    Renderer: iced::advanced::text::Renderer,
{
    iced::widget::text(text::with_names_isolated(content.into_fragment()))
        .line_height(1.0)
        .wrapping(text::Wrapping::WordOrGlyph)
}
