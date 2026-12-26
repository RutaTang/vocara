//! The shared widgets (port of `client/lib/ui/core/widgets`), and the
//! design system's own (`rust/DESIGN.md`): the desktop controls
//! ([`controls`]), the line icons drawn to one optical size
//! ([`line_icon`]) and the unified toolbar every page draws ([`toolbar`]).

pub mod animated;
pub mod button;
pub mod cap_label;
pub mod click_through;
pub mod confirm_dialog;
pub mod controls;
pub mod dismissible;
pub mod each;
pub mod ends_in_view;
pub mod fading_scrollbar;
pub mod fatal_open_screen;
pub mod focus_ring;
pub mod focus_traversal;
pub mod held_modifiers;
pub mod holds_keyboard;
pub mod in_view;
pub mod just_placed;
pub mod keyboard_back;
pub mod keyed;
pub mod last_press;
pub mod line_icon;
pub mod material_slider;
pub mod material_switch;
pub mod material_tooltip;
pub mod on_escape;
pub mod one_button;
pub mod opacity_layer;
pub mod pan_zoom;
pub mod rsuperellipse;
pub mod scroll_fling;
pub mod slide;
pub mod spectrogram_painter;
pub mod stable_subtree;
pub mod studio_button;
pub mod studio_controls;
pub mod studio_hint;
pub mod studio_text;
pub mod text_field;
pub mod tick_boundary;
pub mod toolbar;
pub mod trouble_notice;
pub mod typed_value;
pub mod visible_drop_target;
pub mod waveform_painter;

pub(crate) mod gesture;
pub(crate) mod handed_on;
pub(crate) mod menu_barrier;
pub(crate) mod painter;
pub(crate) mod wrap;
