# Vendored crates

Crates patched in through `[patch.crates-io]` in `rust/Cargo.toml`. Each is
the published crate's source, unchanged but for the marked lines (`vocara:`
comments) and the files named below; `LICENSE` is the upstream project's
(iced 0.14.0's, <https://raw.githubusercontent.com/iced-rs/iced/0.14.0/LICENSE>).

- `iced_wgpu` 0.14.0 (MIT, <https://github.com/iced-rs/iced>):
  - `src/shader/quad/solid.wgsl` draws a quad's border over its fill, as
    Flutter's `BoxDecoration` and iced's own tiny-skia renderer do.
    Upstream draws the border in place of the fill, so a translucent border
    on an opaque fill (a hovered card's coral at 60 %) showed the page
    behind the card through it instead of the card's own fill.
  - `src/geometry.rs` cuts a path of nothing but dots (lines of no length
    with round ends) and upright bars (lines straight down) once, and draws
    each with those triangles, a bar's lower end moved down (`dots`,
    `stroke_dots`). Upstream has each dot cut anew: a ten minute take's four
    curves of the Spectrogram tab took some 90 ms at every size of the
    chart, where the same triangles copied take some 30.
    A shape is filled by a sweep along its longer side (`sweep`): upstream
    always sweeps down, which has every point of a curve sorted in among all
    its rises and falls. The 5,000 points of a loudness curve on a wide
    window took some 35 ms, and take some 3.
    And what a clipped part of a frame draws lies over what the frame drew
    before it (`Frame::paste`): upstream put it under all the frame draws
    itself, so a level meter's track covered its level.
  - `src/text.rs` prepares a kept text again when the bounds it is shown in
    change (`Upload::bounds`), too. Its glyphs outside them are left out as
    it is prepared, and upstream did not ask whether they still are: the
    labels of a kept picture that lay past the edge of a pane were missing
    once the pane had grown (the equalizer's axis, coming up from under the
    dock). What else is kept (a canvas's triangles, an image's pixels) is
    prepared whole, and drawn for the bounds, the scale and the window's
    size of each frame.
  - `src/triangle.rs` steps over the indices of a mesh that is out of view,
    as it does over its vertices: upstream drew the meshes after it in the
    same canvas with its indices.
  - The app's tests of these (`ui/gpu.rs`) run it on the machine's GPU, or
    where there is none on a Vulkan driver in its place:
    `VK_DRIVER_FILES=<lavapipe's lvp_icd.json> cargo test -p vocara_app
    gpu::`. With neither they are skipped, and say so.
  - The effects' layers (see below): `src/effect.rs` and
    `src/shader/effect.wgsl` (new), `src/layer.rs` (`Layer::effect`, an
    effect's layer merging with nothing), `src/lib.rs` (the renderer's
    `start_opacity_layer`, `end_opacity_layer`, `start_clip_layer`,
    `end_clip_layer` and `draw_backdrop_filter`; the preparing and drawing
    loops moved into `prepare_layers` and `render_layers`, which go into a
    group's layers, draw them into an offscreen texture and composite it,
    or in place and put back what lies outside its clip, and filter
    backdrops), `src/engine.rs` (the effects' pipelines),
    `src/window/compositor.rs` (a window's surface allows copies from it,
    where the platform's does, for the backdrop filter and the clip layer
    to read it), and `Cargo.toml` (`iced_tiny_skia`, whose `HardClip` gives
    both renderers the pixels a clip holds; the patched crate iced builds
    anyway, no new crate).
- `iced_tiny_skia` 0.14.1 (MIT, <https://github.com/iced-rs/iced>): the
  effects' layers: `src/effect.rs` (new; with `HardClip` and `PixelBox`,
  public for `iced_wgpu`), `src/layer.rs` (`Layer::effect`), `src/lib.rs`
  (the same five methods; the drawing loop
  moved into `draw_layers`, which draws a group's layers into an offscreen
  pixmap and composites it, or in place and puts back what lies outside
  its clip, and filters backdrops), `src/engine.rs` and `src/geometry.rs`
  (two helpers made visible to the crate). And `src/engine.rs` draws a raw
  text (the app's `studio_text`) through a mask set to its own clip, as
  it draws every other text: upstream drew it through the mask the text
  before it in the layer had left, so a label after a text editor taller
  than its box (a prose field in a scroll view) was not drawn. It also
  draws an editor's text through the mask set to its clip wherever its
  letters reach past the clip, as wgpu clips every text: upstream drew it
  unmasked when the editor's bounds lay within the clip, but an editor
  draws past them (the part of a line scrolled out above that is still in
  view), which drew across a scrolled prose field's border and caption.
  And a frame draws only what changed (`src/layer.rs`): upstream takes
  every raw text, every canvas drawn without a cache and every effect's
  layer for changed, and a raw text's place for its whole clip, so that
  any frame of the app drew nearly the whole window. Raw texts are
  compared by their buffer, uncached canvases by what they draw, a group
  or a clip layer by its layers (`same_text`, `Layer::damage`), a list
  that grew or shrank from both its ends (`differing`), a layer that came
  or went by what it draws (`Layer::drawn`: a caret's), and a raw text
  takes up its glyphs' box (`src/text.rs`' `ink_bounds`), inside its own
  clip, which upstream did not hold it to: a label longer than its box ran
  on past it. A paragraph's and an editor's text take up theirs too, where
  upstream took their lines' box: a letter shades beside it (a "g" under a
  line as tall as its letters), and that was painted over itself, darker
  at every change.

  With so little drawn again, what upstream's damage gets wrong shows.
  Each of these left something behind, left something out, or drew over
  itself, and a test turns random pages into one another to hold what is
  drawn in parts against the whole (`ui/redrawn.rs`, `ui/random_pages.rs`):
  - `src/layer.rs`, `Layer::damage`: a text that takes another's place in
    the list is where its own canvas has it, not where the other's did; two
    canvases' texts are not the same where one has moved; two paragraphs or
    editors as large as each other are not for that the same; a canvas's
    text that ends or is centered at its point is on that side of it too,
    and one in lines goes on below its bounds (`text_bounds`).
    `Layer::damaged`: what is less than a point across is drawn too, a
    backdrop filter in one go with all it reads, and no more than a window's
    worth however many parts have moved (`add`).
  - `src/engine.rs`: a quad's shadow is drawn inside the clip and counts as
    its place (`shadowed`); a clip holds whole pixels, those whose centers
    it holds, as wgpu's scissor takes them (`within`); what is drawn beside
    a part is told by all it may shade: a stroke's sharp corners and square
    ends, a turned picture's corners, a canvas's text; and the mask is set
    for what a clip cuts alone (`ClipMask`).
  - `src/geometry.rs`: a canvas's text is cut to its canvas, as wgpu's.
  - `src/raster.rs`: a picture lies on its bounds, not on a whole pixel of
    its own, which drawn large takes up many.
  - `src/effect.rs`, `HardClip::mask`: the pixels a clip holds are read off
    the whole shape, whichever of them are asked for.
  - `src/primitive.rs`: a stroke's outer half; `src/lib.rs`: the pixels the
    damage's edge cuts, out to whole ones.

  `Item` and the `tiny_skia` crate are exported for the app's tests of it.
  Upstream cuts nothing `Frame::with_clip` draws to its region, and this
  only its texts.
- `iced_renderer` 0.14.0 (MIT, <https://github.com/iced-rs/iced>):
  `src/lib.rs` exports `iced_tiny_skia` as it does `iced_wgpu`, and
  `src/effects.rs` (new) is the `Effects` trait the app's widgets call,
  implemented by both renderers and by the fallback renderer that is
  `iced::Renderer`, and `BackdropFilter`.
- `iced_graphics` 0.14.0 (MIT, <https://github.com/iced-rs/iced>):
  `src/text.rs`' `align` lays a single line that reads from the right
  (Arabic, Hebrew) out again in a room of its own width, as it does several
  lines and a line without an alignment. Upstream finds that it must, and
  forgets it as it clears the line's alignment: the line stayed where it was
  laid out, at the right end of the room it was measured in, and was drawn
  there, past the edge of what it was in. A centered lyric line was not
  shown, a take's name stood on the next one's strip, and on a canvas, whose
  room has no end, a debug build panicked. Nor is it laid out in more than
  its room for a space that ends one of its lines and has none there
  (`words_width`): that moved all of its lines past its right end. And a
  single line that ends with a space keeps its alignment, which upstream
  clears, so that it is aligned by its words (cosmic-text, below). The app's
  tests of it are in `ui/right_to_left.rs`.
  The caret and the selection of `src/text/editor.rs`, and of the app's
  one-line fields, stand where the letters of a line are drawn that is read
  from the right or has words that are (`cosmic_text::letters`, below).
  Upstream adds up the widths of the glyphs before a letter from the left end
  of the field: in a line read from the right, which stands at its right end,
  the caret and the marked letters were drawn far from the text. It also
  takes a line to start with its first glyph and to end with its last: with
  the caret before a number that such a line starts with ("12 שיר"), whose
  last digit is the first glyph, it looked for a row above the first and
  panicked. An arrow
  that lets go of a selection leaves the caret at the end of it that the
  arrow points to in such a line too, where upstream takes the last letter
  for the right one. An arrow up or down, or a page, goes on from the end of
  the selection that it points to, where upstream only lets go of it. The
  caret is drawn on the row that the cursor's moves take it to be on
  (`letters::row`), which `Editor::caret_row` tells the app, and at the side
  of a word that was clicked (`letters::caret`). `Editor::caret`,
  `Editor::press` and `Editor::stand_as` let the app's ⇧-click and its copy
  of a text go by that as a drag does (`Buffer::dragged`, below). The app's
  tests of it are in `ui/core/widgets/text_field/tests.rs`.
- `cosmic-text` 0.15.0 (MIT OR Apache-2.0,
  <https://github.com/pop-os/cosmic-text>; `LICENSE-MIT` and
  `LICENSE-APACHE` its own; only `src`, the manifests, the licenses and
  the README vendored, the `[[test]]` and `[[bench]]` targets dropped from
  `Cargo.toml`, whose files are not): a face drawn at a fixed instance of
  its variation axes, which the labels Flutter set in the system UI font
  need (the text toolbar's and the canvas labels': that face at the
  instance Flutter's Skia drew each weight at, untracked;
  `rust/crates/vocara_app/src/ui/core/system_font.rs`).
  Upstream varies a face along its weight axis alone, the weight asked
  for, every other axis at its default, and its shaper (harfrust) applies
  a face's `trak` table at 12 pt when the face has a `STAT` table.
  `FontSystem::set_face_instance` (`src/font/system.rs`) gives one face a
  `FaceInstance` (`src/font/mod.rs`): user coordinates on its axes, set
  after the weight's, whether it is untracked, and OpenType features every
  run shaped in it takes before its attributes' own (`src/shape.rs`,
  `shape_fallback`: for a canvas's text, which carries none, set in a copy
  of a face with `tnum`: `studio_text::tabular_font`); every `Font` of that
  face then takes them, in `Font::new_with_instance`: its metrics, the
  shaper's instance (advances, positioning, substitutions), the outlines
  swash draws (`src/swash.rs`: the same normalized coordinates, for the
  images and the outline commands), and, untracked, the shaper reads the
  face through a copy of its table directory without its `trak` record
  (`untracked_directory`, `shaped_font`). Setting one drops that face's
  cached fonts and shape plans (`ShapeBuffer::forget_font`, `src/shape.rs`).
  A face without an instance is drawn as upstream draws it.

  Its lines are laid out as Flutter's SkParagraph laid them out (Skia
  `ea7cdbc6b986bbefcbac92fa429782e59518510f`, which Flutter 3.38.4 pins;
  the rules, with their sources, are in
  `rust/crates/vocara_app/src/ui/core/text.rs`), where upstream centres a
  line's glyphs' ascent and descent in the line height, unrounded:
  `src/layout.rs` adds `RunMetrics` (a run's font size, ascent, descent,
  line gap and own line height: `Run::calculateMetrics`, the font's own
  ascent and descent with half the line gap above and half below without
  a height, a height multiplier within `SK_ScalarNearlyZero` of zero
  being none, else those scaled by the height over their sum), `LineBox`
  (a line's height rounded to the nearest pixel, its baseline its ascent
  rounded half up: `InternalLineMetrics::height`, `TextLine`'s
  `correctedBaseline`), `LayoutLine::runs` and `LayoutLine::line_box`
  (the largest ascent and descent of its runs; an empty paragraph's by
  `ParagraphImpl::computeEmptyMetrics`, its leading the font's line gap),
  and `FontVerticals` (a font's ascent, descent, line gap and units per
  em, scaled to a size in `f64` and made `f32`s, as CoreText gave Skia
  its metrics); `src/shape.rs` records a glyph's font's verticals
  (`ShapeGlyph::vertical`) and a line's runs as it lays the line out;
  `src/buffer_line.rs` gives a line without glyphs
  its default font's run (`BufferLine::default_run`); `src/buffer.rs`
  makes `LayoutRunIter` (every line's `line_top`, `line_y`,
  `line_height`, so every renderer and measure) and the scroll
  (`shape_until_cursor`, `shape_until_scroll`) take each line's box, so
  lines lie on whole pixels one under the other, takes a line height of
  zero as a line without a height (upstream panics; `Buffer::new`,
  `Buffer::new_empty`, `Motion::Vertical`), adds
  `Buffer::is_empty_paragraph`, and keeps the scroll from moving past a
  line no pixel tall, which would never stop. `shape_until_scroll` holds a
  scroll inside the first line (one paragraph wrapped over more lines than
  show) to show its last line at the bottom, as upstream holds one past a
  later line: one long paragraph scrolled on until its last line alone
  showed. `LayoutGlyph::physical`
  (`src/layout.rs`) rounds a glyph's vertical origin to the nearest device
  pixel, half up, as Skia places a glyph (`SkGlyphPositionRoundingSpec`),
  where upstream truncates; `src/math.rs` drops the `truncf` no longer
  used. A face's ascent and descent are the ones it is shaped with
  (skrifa's: `hhea`'s with their `MVAR` deltas at its instance, or
  `OS/2`'s typographic ones for a face that asks for them, the same for
  every face the app draws with), its line gap `hhea`'s with its `MVAR`
  delta whatever `OS/2` asks for (`Font::line_gap`, `src/font/mod.rs`:
  Lucide asks for its typographic line gap of 90 units, `hhea`'s is 0):
  what CoreText gave Skia. The `syntect` and `vi` editors (features the
  workspace does not enable) still step by the line height.
  `src/letters.rs` (new) says where the letters of a line stand, whichever
  way they are read, which row of a wrapped line a cursor is on, and which
  place of a row is the nearest to a point. By it a row starts and ends in
  the text (`letters::bytes`), for `Home`, `End` and a click before or past
  it: upstream takes its first and its last glyph for that, which in a row
  with words of both directions are those at its ends as drawn, so `End` in
  "Hello שיר" went into the last word. `Motion::Up` and `Motion::Down`, and
  so the pages, go to the place of the next row nearest to the one they began
  at, and past the first and the last row to the text's start and its end;
  any other move, a click and an edit (`src/edit/editor.rs`) end such a run.
  Upstream counts glyphs, so the caret drifted along with every row whose
  letters were wider or narrower, and stays in the first and the last row.
  `Buffer::layout_cursor` (`src/buffer.rs`) lays out a cursor at a glyph edge
  of the other affinity than the edge's at that edge: upstream put it at its line's start, so a cursor at a line's end
  `After` (where `BufferEnd` and `Left` from the next line's start leave
  it) scrolled the editor to a wrapped line's first row while the caret
  was at its end; and a cursor inside a glyph of several letters (the Arabic
  "لا") on the row that shows it, where upstream put it at the line's
  start. A click (`Buffer::hit`, `src/buffer.rs`) in such a glyph finds the
  first of its letters at its right end, where they are read from the right:
  upstream takes them from the left, the two of that "لا" the other way
  round. A cursor also says which side of its letters its caret is drawn at
  (`Cursor::drawn`, `src/cursor.rs`), which a click and `Motion::Up` and
  `Down` name: at the edge of a word that reads the other way than its row,
  one place of the text is in two of the row, and a click past "baby" alone
  in a row of a Hebrew paragraph drew the caret at the other side of the
  word. An edit (`src/edit/editor.rs`) in a line with letters of both
  directions (`letters::drawn_in`) names the end of the letter before it, so
  the caret is beside the letter just typed, and on its row
  (`letters::row`), not at the end of the line, which in "Hello שיר" is at
  the other side of the word, as Chrome has it. A forward delete leaves it
  where it was drawn (`Buffer::drawn_at`). A caret that any other move put
  there is drawn as Chrome draws every one (`letters::caret`): at the row's
  start and end there, and elsewhere beside the letter that reads as the
  line does. After spaces that a full row has no room for, and does not
  show, the caret is at the row's end. And a drag
  (`Buffer::dragged`, `Editor::drag_to`) takes such an edge for either of
  the two places of the text it stands for, as Chrome does
  (`letters::dragged`): while its other end is in the word, for that side of
  the nearest letter, otherwise for where the row goes on. It tells both of
  its ends anew at each move, from where it was pressed
  (`src/edit/editor.rs`); a selection grown from another
  (`Buffer::grown`) keeps its other end. Upstream took the row's start or
  end either way: a drag over the whole of that "baby" marked nothing, and
  one from its middle past its right end the letters left of it.
  A forward delete (`Action::Delete`, `src/edit/editor.rs`) marks the
  cursor moved, so the editor scrolls to the caret it leaves in place.
  A family of the fallback lists is taken at its face nearest the weight
  asked for (`src/font/fallback/mod.rs`): upstream passed over a family
  without a face of that very weight for any other font that has one, so a
  label in Inter Medium, which has no ♯, took it from a monospaced font
  ("F ♯ 3").
  A line of both directions wraps before a word that begins a run of the
  other one (`ShapeLine::wrap_before_span`, `src/shape.rs`), at the last
  space or the last break between two words of a run before it: upstream
  wraps only between the words of one run, so that word stuck out of its
  line by all of its length.
  And a word longer than its line, broken inside, keeps all of its letters
  where its run reads the other way than its paragraph and has a word before
  it (a link in a Hebrew note, after its first word): upstream leaves out
  its first line's worth of letters (`src/shape.rs`, marked).
  The spaces a line ends with stand after all of its words
  (`ShapeLine::set_spaces_at_the_end`, `src/shape.rs`), as Unicode has them
  (UAX #9, L1): upstream leaves them in the run of the last word, so in one
  that reads the other way than the paragraph the space was at the line's
  margin and its words beside that. And a line is centered, or held to a
  margin, by its words, as in a browser: upstream counts those spaces.
  A wrapped line starts with a word, as in a browser: of the spaces before it
  that the line above has no room for, no line shows any (`src/shape.rs`,
  marked). Upstream leaves out two of them, or one after a word longer than
  its line that is not broken, and begins the line with the next, or gives
  the rest a line of their own.
  A line with a character that ends a paragraph but no line here (U+2029,
  U+0085, U+001C to U+001E) reads as one paragraph, the way it starts, and a
  row of a number nested as deep as Unicode lets it is laid out: upstream
  panics on both (`src/shape.rs`, marked).

Moving to a new cosmic-text release: carry the marked lines over (or drop
the patch if upstream comes to take a face's variation coordinates and to
leave a face untracked, and to lay its lines out on whole pixels as
SkParagraph does), and keep the version iced's renderers use.

- `iced_winit` 0.14.1 (MIT, <https://github.com/iced-rs/iced>): the run
  loop hands the app each wheel event's gesture, which iced's
  `WheelScrolled` cannot carry (`rust/crates/vocara_app/src/ui/core/
  widgets/pan_zoom.rs` takes it). `src/gesture.rs` (new) reads, while
  `src/lib.rs` converts winit's `MouseWheel`, the scroll event AppKit is
  dispatching (`NSApp.currentEvent`: winit calls its handler from the
  view's `scrollWheel:` and iced converts the event before returning) for
  its phase and momentum phase, which winit merges, checks it is the
  event winit made the delta of, and runs Flutter's macOS embedder over it
  (`dispatchGestureEvent:`: pan-zoom start, update and end; momentum
  dropped; a scroll without phases a signal); each wheel event then goes
  to the interface in an update of its own with its gesture set
  (`gesture::update_pass`, `gesture::current`), as every event does
  through `src/pass.rs` (new: `pass::hand_in`, a window's events;
  `pass::draw`, its frames), which a test's window goes through too. A
  trackpad's pinch,
  which winit reports itself (`PinchGesture`, from the view's
  `magnifyWithEvent:`) and iced drops, runs through the same embedder
  (`Embedder::pinch`: Flutter's made it part of the pan-zoom gesture, one
  gesture with a scroll under way at the same time, its end held while the
  other kind is under way, each update's `scale` 2 to the power of the
  gesture's magnifications so far, `Wheel::scale`), timed by the `NSEvent`
  AppKit is dispatching when it is the one winit made it of; `src/lib.rs`
  hands it to the interface as a `WheelScrolled` of no delta with its
  gesture (`gesture::pinch_event`), hit tested at the cursor, which winit
  moves to the pinch first. A rotation (`RotationGesture`, the embedder's
  third kind) is not read. The window's losing its focus
  (`WindowEvent::Focused(false)`) ends the gesture under way, if one is,
  and resets the embedder (`Embedder::focus`; Flutter's had no such
  reset), handed over as a `WheelScrolled` of no delta
  (`gesture::end_event`): a pinch whose end AppKit never sent held every
  later scroll inside it, its start dropped and its end held. winit reads no
  trackpad touches, which Flutter's embedder turned into an inertia
  cancel (`touchesBeganWithEvent:` within 50 ms of the momentum's last
  `Changed`, once per momentum, none after a pan-zoom start): `src/lib.rs`
  has each window it makes set up by `gesture::accept_touches`, which
  gives the window's view (winit's `WinitView`) indirect and resting
  touches, as Flutter's view had them, and adds to its class at runtime
  (`class_addMethod`, once per class; a method the class had of its own
  would be replaced) a `touchesBeganWithEvent:` that records the touch
  (its view, time and place) and calls through to the implementation the
  class had (`NSResponder`'s). Before each event it handles, the run loop
  takes the touches recorded (`gesture::take_touches`), runs the
  embedder's rule over each (`Embedder::touched`) and hands each cancel to
  its window's interface as a `WheelScrolled` of no delta, with its
  gesture, hit tested where the touch was (`gesture::cursor`).
  iced hands a frame's events to the interface in one update with one
  cursor, where the pointer was once they were all in, so a slow frame's
  double click had its second press judged where the hand had moved on
  to (a dialog's guard let it through to the button there), and a drag let
  go went on to there. `src/lib.rs` records, as each event is converted,
  the window's cursor then (`gesture::Arrival`: winit moves the cursor to
  a press first, a touch carries its place) and, on macOS, the time of the
  `NSEvent` AppKit is dispatching when it is the one winit made a mouse
  button's event of (its type and `buttonNumber`, read before a
  control-click becomes the right button's; `gesture::button_time`), none
  where it carries none (a timestamp of 0, as a program that posts one may
  leave it; `gesture::time_at`);
  `gesture::update_pass` hands each button's press or release and each
  finger's press, lift or loss to the interface in an update of its own,
  and the events between them a run at a time, each with the arrival of
  its last event set (`gesture::arrival`), and `gesture::cursor` gives it
  the arrival's cursor. The interface is built again only once the batch
  is handed in, so a double click whole in one batch had both its clicks
  answered by the same button (a toggle switched back, two dialogs
  answered). So once a click, or a first press of Return or Escape (each
  handed in alone too), has been answered (it published a message, or left
  the interface outdated), the next press, key press or input method's text
  and all that follows it wait for the next pass, after the redraw
  (`gesture::hold_back`, `pass::Held`); after another key, or a repeat, that
  was answered only a press does, so typing stays in one update. And as
  iced's interface leaves off where an
  overlay closes part way through an update (fewer statuses than events),
  with no word of the rest, a pass stops at the first event without a
  status and holds from there: counted by the statuses alone, a click after
  the Escape that closed a menu was handed in twice. The app times a
  pointer event by its arrival's time where there is one
  (`pan_zoom::event_time`); off macOS winit drops the times.
  `src/window.rs` keeps the sooner of two times a window is to be drawn at
  (`window::asked`), dropped once a frame is drawn at or past it
  (`window::left`): upstream the last widget to ask had its way, and a
  dialog waited for a frame that never came.
  `src/conversion.rs` hands a precise (pixel) delta over in logical
  pixels, as every other position: winit's are physical, so iced scrolled
  twice a trackpad's travel on a Retina screen. `Cargo.toml` adds the
  objc2 0.6 AppKit and Foundation bindings (macOS only) the reading and
  the touches use. `src/lib.rs` also allows futures' `try_next`,
  deprecated since the release, whose warning a path dependency shows.
  winit reports no pointer during a drag in from another app (Finder) and
  has no `draggingUpdated:`: `src/drop_pointer.rs` (new) reads the pointer
  from AppKit (`mouseLocationOutsideOfEventStream`), and `src/lib.rs` moves
  the cursor there (a `CursorMoved` of its own, `synthesize`) before a
  `HoveredFile` or `DroppedFile` where it is not already, again about 30
  times a second while a file hovers (`drop_pointer::Drag`, the loop woken
  for each read), and lets it leave (`CursorLeft`) after
  `HoveredFileCancelled`. `src/window/state.rs` adds `cursor_position`.
  winit says when nobody can see a window (`Occluded`: covered, minimized,
  on another Space), which iced drops, and the run loop goes on drawing it:
  `src/occlusion.rs` (new) keeps it, and `src/lib.rs` hands each frame in
  with `occlusion::covered` saying so and draws the window as it is
  uncovered, so a dialog does not take frames nobody saw for having been
  read. winit says so only as it changes, so at a window's first frame
  AppKit is asked (`occlusion::hidden`, `NSWindow.occlusionState`); and a
  press, a wheel's turn or a touch in a window uncovers it, whatever winit
  last said.
  On macOS a control-click is a secondary click, as AppKit takes it:
  `src/secondary_click.rs` (new) and `src/lib.rs` report a left press with
  Control held, and its release, as the right button's.
  winit 0.30.13's view commits an `insertText:replacementRange:` only
  while it has marked text (typed text goes out as the key press's), so
  text macOS inserts with no key press and nothing marked (Edit ▸ Emoji &
  Symbols, dictation) reached no field: `src/insert_text.rs` (new) gives
  the view's class, by the touches' runtime means, a `keyDown:` that notes
  a key press is handled while it calls through, and an
  `insertText:replacementRange:` that calls through first (winit does
  everything it did, a composition's commit included) and then records
  the text when no key press is handled, nothing is marked after the call,
  and nothing is replaced (`insert_text::dropped`); `src/lib.rs` accepts
  each window (`insert_text::accept`) and, before each event, hands each
  record to its window's interface as an input method commit
  (`insert_text::take`). `Cargo.toml` adds the Foundation features it reads.
  winit's window delegate answers `draggingEntered:` with "copy" and has
  no `draggingUpdated:`, so the copy badge showed over the whole window
  and a drop beside every target landed on nothing: `src/drag_operation.rs`
  (new) gives the delegate's class a `draggingUpdated:` (added, never
  replaced) that answers "none" only where the app, in the update for the
  cursor's last move under the hovering file, found no drop target taking
  it at that very spot (`drag_operation::reached`, called by the app's
  targets); anywhere it has not looked yet it answers "copy", as before.
  `src/lib.rs` brackets those updates (`open`, `close`) and clears the
  verdict as a drag starts, drops or leaves; `src/drop_pointer.rs`'s read
  is split out for it (`position_in`).
The effects' layers are compositing iced has no primitive for, which
Flutter did:

- An **opacity layer** (Flutter's `Opacity`, `FadeTransition`): a subtree
  drawn into a layer of its own and composited at an opacity, so where its
  parts overlap the topmost shows, not a blend of each part at the
  opacity. The renderer draws the subtree into a stack of layers of its
  own (iced's text, image, quad, mesh and canvas batches, its clips and
  transformations, all as at the top level), which goes into the
  enclosing stack as one layer: drawn offscreen (a texture, a pixmap)
  cleared to transparent, then over what lies behind it at the opacity
  (premultiplied source over), inside its bounds and the clip of the
  layer it was started in (iced's layers do not clip each other, but a
  group stands for what that layer would have drawn).
- A **clip layer** (Flutter's `ClipPath` with `Clip.hardEdge`, which
  Skia applies without antialiasing): a subtree, in a stack of layers of
  its own as an opacity layer's, drawn in place exactly as it would be
  without the clip (its antialiased edges and all), after which every
  pixel of its bounds whose center the clip's path does not hold (nonzero
  winding) is put back as it was before it. Skia's hard clip kept each
  drawing off those pixels instead; with a clip that is all or nothing on
  each pixel, the two leave the same pixels. tiny-skia saves the pixels and
  puts them back on the CPU; wgpu copies them out of the target before the
  subtree and draws them back after it (a pass without blending,
  `restore`), discarding the pixels the clip holds.
- A **backdrop filter** (Flutter's `BackdropFilter` in a `Clip.hardEdge`):
  a layer that blurs what was drawn before it under a shape (a Gaussian,
  each pixel beyond the target's edge the nearest one inside, as a composed
  filter's `TileMode.clamp`), applies a color matrix to the unpremultiplied
  result, and draws it over what was there on the pixels whose centers the
  shape holds.

Both renderers compute them in the same float arithmetic on the same
sRGB-encoded, premultiplied 8-bit values, each result rounded once, so they
draw the same pixels: `iced_wgpu`'s shaders step for step as
`iced_tiny_skia`'s loops (the Gaussian's weights computed alike on the
CPU), the blur's horizontal pass kept in floats in both. Which pixels a
clip (a clip layer's, a backdrop filter's) holds is found once, for both,
by `iced_tiny_skia::HardClip::mask`: tiny-skia's fill without
antialiasing (Skia's, ported) of the path under the layer's transformation
and the scale factor, which wgpu uploads as an 8-bit texture and its
shaders discard by. A clip layer's subtree is drawn by each renderer's own
pipelines; tiny-skia draws a shape that crosses its layer's box (the clip's
bounding box, inside a clip layer) through a mask, which rounds within one
8-bit step of drawing it unmasked.

Moving to a new iced release: re-check whether upstream composites the
border over the fill, and drop that patch if it does; and whether its
`align` keeps `needs_relayout` for a line that reads from the right, and
drop `iced_graphics` if it does; carry the effects' layers over (upstream
has neither), keeping the three renderers' drawing loops as upstream's with
the effects' branches added.

Moving iced_winit to a new release: carry the new modules and the marked
lines over (`src/pass.rs`'s test reads off `src/lib.rs` that it goes
through them); drop the logical pixel delta if upstream scales it, the
arrivals if iced comes to hand each event its own cursor and time, the
passes if it comes to build the interface again between a batch's events,
`occlusion` if it passes `Occluded` on, `window::asked` and `left` if it
comes to keep the sooner frame, and the whole patch if winit and
iced come to pass the momentum phase, the pinch and the trackpad's touches
on, and `drop_pointer` if winit comes to report the
pointer during a drag in (`draggingUpdated:`), and `drag_operation` if
its delegate comes to answer `draggingUpdated:` itself (the method is then
not added, and the badge is winit's again). Moving winit to a new
release: check that its view still lets touches through to the method
added to its class (CI's `macos_touches` test does), and whether its
`insertText:replacementRange:` still drops unmarked text outside a key
press (drop `insert_text` if it commits it).
