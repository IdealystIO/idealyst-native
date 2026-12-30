//! `idea-ui` — a cross-platform component library built on the
//! idealyst framework's primitives.
//!
//! # Theme
//!
//! Idea-ui's stylesheets read from an [`IdeaTheme`](theme::IdeaTheme)
//! — a *trait*, not a struct. Apps install a concrete theme value
//! (typically [`light_theme()`] or [`dark_theme()`], or their own
//! type implementing the trait) via [`install_idea_theme`]. See the
//! `theme` module for how to extend the theme with custom fields.
//!
//! # Tones and variants
//!
//! Themed components (Button, Tag, Chip, …) take a `tone` (semantic
//! `tone::Primary`/`tone::Danger`/… or a palette hue) and a `variant`
//! (`variant::Filled`/`Soft`/`Outlined`/`Ghost`). Both are extensible:
//! apps add their own by implementing [`Tone`]/[`Variant`] on a marker
//! type (or with the `tone!`/`variant!` macros), and the marker then
//! works in every tone-aware component.
//!
//! Quick start:
//!
//! ```ignore
//! use runtime_core::{component, signal, ui, Element};
//! use idea_ui::{
//!     install_idea_theme, light_theme, tone, typography_kind, variant, Button, Card, Stack,
//!     StackGap, Typography,
//! };
//!
//! #[component]
//! pub fn App() -> Element {
//!     install_idea_theme(light_theme());
//!     let count = signal(0);
//!     ui! {
//!         Stack(gap = StackGap::Lg) {
//!             Typography(content = "Hello, idea-ui".to_string(), kind = typography_kind::H1)
//!             Card {
//!                 Typography(content = format!("Count: {}", count.get()))
//!                 // PascalCase `Button` is idea-ui's themed clickable;
//!                 // lowercase `button` is the framework's raw `<button>`
//!                 // primitive (use it when you want native chrome with
//!                 // no idea-ui styling).
//!                 Button(
//!                     label = "Increment".to_string(),
//!                     on_click = std::rc::Rc::new(move || count.update(|n| *n += 1)),
//!                     tone = tone::Primary,
//!                     variant = variant::Filled,
//!                 )
//!             }
//!         }
//!     }
//! }
//! ```
//!
//! # Cargo features
//!
//! - `table` (default) — the themed [`Table`] component and its `table`
//!   SDK dependency. The one feature here that still removes linked code.
//! - `robot` — turns on `runtime-core/robot` and nothing else. Every
//!   component forwards its `test_id` prop to its interactive primitive in
//!   every build (inert unless the runtime's robot is on), so test ids
//!   work under `idealyst dev` / `idealyst test` without this feature.
//!
//! ## Primitive families per component (non-gating)
//!
//! The component set is unconditional: handlers are registered into a
//! `runtime_scene::Registry` by
//! `runtime_vocabulary::handlers::register_builtins`, and reachability from
//! that boot seam (plus LTO), not a cargo feature, decides what links. A
//! per-family cargo feature here could only delete components while
//! shrinking nothing; see this crate's Cargo.toml for where a real
//! per-family gate would belong.
//!
//! The family map is recorded here because it is what a per-family gate
//! would need if `register_builtins` is ever split behind features:
//!
//! | Family | Components that (transitively) render it |
//! | --- | --- |
//! | `icon` | Icon, IconButton, Breadcrumbs, Checkbox, Switch, Slider, Pagination (+ Button, Alert, Field, Select, Toast) |
//! | `image` | Image, Avatar |
//! | `text-input` | Textarea (+ Field, Autocomplete) |
//! | `activity` | Spinner (+ Button's loading state, Alert, Field, Toast) |
//! | `portal` | Menu, Popover, Tooltip, HoverCard (+ Select, Autocomplete, Modal, Toast) |
//! | `presence` | (+ Modal, Toast) |
//!
//! Multi-family components need every family listed for them: Button =
//! icon + activity, Alert = icon + activity, Select = icon + portal,
//! Modal = portal + presence, Field = icon + activity + text-input,
//! Autocomplete = text-input + portal, Toast / ToastHost = icon +
//! activity + portal + presence.

pub mod breakpoint;
pub mod components;
pub mod testing;
/// Civil date/time values + token formatting for the date components
/// (`Calendar`, `DatePicker`, `DateInput`, …) — chrono-free by design.
pub mod date;
/// Smart-typing mask for the typed date/time inputs — auto-inserted
/// delimiters + segment auto-advance, derived from the format tokens.
pub(crate) mod date_mask;
pub mod intent;
/// The words components draw themselves, installable by the app.
pub mod labels;
pub mod modifiers;
// Compile-checked usage examples for idea-ui components. `recipe!`
// self-gates on the `catalog` feature, so this module is empty (zero
// cost) in production and only materializes when the catalog is built.
// `pub` so the catalog-docs build script can reference each no-arg
// recipe fn by path (`idea_ui::recipes::<name>`) and render it live —
// the whole module is still nothing in production (catalog off).
pub mod recipes;
/// Build-tree introspection for this crate's (and idea-ui-nav's) unit
/// tests — see the module docs. Hidden: test support, not surface.
#[doc(hidden)]
pub mod test_support;
pub mod theme;
/// The phone tap area (`tap_area`: `Button`, `IconButton`, `Checkbox`,
/// `Radio`) and the phone tap-target floor (`touch_target`: form controls and
/// rows) at the `Xs`/`Sm` breakpoints, both `MIN_TOUCH_TARGET_PX`.
pub mod touch;
mod theme_runtime;

// `theme`, `intent`, `theme_runtime`, and the extensible-system trait
// surface live in the sibling crate `idea-theme`. The local
// `theme`/`intent`/`theme_runtime` modules above are thin re-export
// shims so `idea_ui::theme::*` / `idea_ui::intent::*` paths resolve.

// Convenience re-exports at the crate root, so apps can write
// `use idea_ui::{Button, install_idea_theme, …}`.
pub use idea_theme::theme::{
    dark_theme, idea_color, idea_header, idea_theme_palette, install_idea_theme,
    install_idea_theme_reactive, install_idea_theme_schemes, light_theme, set_idea_color_scheme, set_idea_theme, Colors,
    Effects, IdeaTheme, IdeaThemeDefaults, IdeaThemeRef, IntentColors, Intents, Radius, Spacing,
};
// NB: `idea_theme::theme::Typography` (the typography *theme* struct) is
// intentionally NOT re-exported at this crate root — the root `Typography`
// name is the component tag alias (below). Reach the theme struct via
// `idea_theme::theme::Typography` if you need it for theme construction.
pub use idea_theme::{
    active_theme, active_theme_untracked, install_theme, install_themes, set_theme,
    theme_installed, ThemeTokens, TokenEntry, TokenValue, Tokenized,
};
// The token vocabulary — how a stylesheet names a theme token. Inside a
// `stylesheet!` the block binding carries it (`base(t) { padding:
// t.spacing.md() }`); outside one, `tokens()` hands over the same
// namespace. Both spell the token typed, so a name nothing installs is a
// compile error rather than a value that silently renders its fallback.
// See the theming guide.
pub use idea_theme::{
    tokens, ColorTokens, DangerTokens, EffectTokens, IdeaTokens, InfoTokens, IntentTokens, NeutralTokens,
    PrimaryTokens, RadiusTokens, SecondaryTokens, SpacingTokens, SuccessTokens, TypographyTokens,
    WarningTokens,
};
// The string-driven peers, for a name computed at runtime — and the
// canonical-name predicates tooling uses to validate one.
pub use idea_theme::{
    canonical_color, canonical_length, is_canonical_color_token, is_canonical_length_token,
    theme_color, theme_length, CANONICAL_EFFECT_TOKENS, CANONICAL_INTENT_TOKENS,
    CANONICAL_LENGTH_TOKENS, CANONICAL_NEUTRAL_TOKENS,
};
pub use idea_theme::{
    Danger, Info, Intent, IntoRcIntent, Neutral, Primary, Secondary, Success, Warning,
};

pub use breakpoint::{
    breakpoints, current_breakpoint, install_breakpoints, Breakpoint, Breakpoints,
};

// Each component re-exports both the PascalCase tag (which is both the
// function and a `pub type Tag = TagProps` alias emitted by `#[component]`)
// and the `*Props` struct + any companion enums. `ui! { Foo(...) }` resolves
// `Foo` via the type alias, while direct fn-call sites resolve to the fn —
// they coexist in different namespaces.
pub use components::alert::{Alert, AlertClose, AlertIcon, AlertProps, AlertRestyle, AlertSlotStyles, AlertStyles, AlertVariant};
pub use components::autocomplete::{
    Autocomplete, AutocompleteProps, AutocompleteSize, AutocompleteSlot, AutocompleteSlotCx, AutocompleteSlotStyles,
    AutocompleteStyles, AutocompleteTrailing,
};
pub use components::avatar::{
    Avatar, AvatarProps, AvatarRestyle, AvatarSize, AvatarSlotStyles, AvatarStyles, AvatarVariant,
};
pub use components::button::{
    Button, ButtonBlock, ButtonDimmed, ButtonLayout, ButtonProps, ButtonRestyle, ButtonShape, ButtonSize,
    ButtonSlotStyles, ButtonStyles, ButtonVariant,
};
pub use components::breadcrumbs::{Breadcrumbs, BreadcrumbsProps, BreadcrumbsSlotStyles, BreadcrumbsStyles, Crumb};
pub use components::calendar::{
    Calendar, CalendarProps, CalendarSel, CalendarSlotStyles, CalendarStyles, RangeCalendar, RangeCalendarProps,
};
pub use components::card::{Card, CardPadding, CardProps, CardRestyle, CardSlotStyles, CardStyles, CardVariant};
pub use components::date_input::{DateInput, DateInputProps, DateTimeInput, DateTimeInputProps};
pub use components::date_picker::{
    DatePicker, DatePickerProps, DateRangePicker, DateRangePickerProps, DateTimePicker,
    DateTimePickerProps,
};
pub use components::time_input::{TimeInput, TimeInputProps};
// The date components' value vocabulary — apps hold these in their state.
pub use date::{CivilDate, CivilDateTime, CivilTime, DateLabels, Weekday};
pub use labels::{install_ui_labels, ui_labels, PagerCount, UiLabels};
pub use components::center::{Center, CenterProps};
pub use components::checkbox::{
    Checkbox, CheckboxChecked, CheckboxDimmed, CheckboxProps, CheckboxRestyle, CheckboxSize, CheckboxSlotStyles,
    CheckboxStyles, CheckboxVariant,
};
pub use components::chip::{
    Chip, ChipInteractive, ChipProps, ChipRestyle, ChipSize, ChipSlotStyles, ChipStyles, ChipVariant,
};
pub use components::grid::{Grid, GridProps};
pub use components::icon::{Icon, IconProps};
pub use components::image::{Image, ImageProps};
pub use components::link::{Link, LinkAction, LinkProps, LinkRestyle, LinkSlotStyles, LinkStyles};
pub use components::list::{
    List, ListItem, ListItemActive, ListItemInteractive, ListItemProps, ListItemSlotStyles, ListItemStyles,
    ListProps, ListSlotStyles, ListStyles,
};
pub use components::menu::{
    menu_checkbox, Menu, MenuEntry, MenuItem, MenuItemProps, MenuLabel, MenuLabelProps, MenuProps,
    MenuActive, MenuChecked, MenuDimmed, MenuSeparator, MenuSeparatorProps, MenuSlotStyles, MenuStyles, SubMenu, SubMenuProps,
    SubMenuSlot, SubMenuSlotCx,
};
pub use components::pagination::{Pagination, PaginationProps, PaginationSlotStyles, PaginationStyles};
pub use components::tooltip::{
    Tooltip, TooltipProps, TooltipSlotStyles, TooltipStyles, TOOLTIP_DELAY_MS, TOOLTIP_DISMISS_MS,
    TOOLTIP_SKIP_DELAY_MS,
};
pub use components::hover_card::{
    HoverCard, HoverCardContent, HoverCardProps, HoverCardSlotStyles, HoverCardStyles, HOVER_CARD_CLOSE_DELAY_MS,
    HOVER_CARD_DEFAULT_OFFSET, HOVER_CARD_OPEN_DELAY_MS,
};
pub use components::radio::{
    Radio, RadioAxis, RadioChecked, RadioDimmed, RadioGroup, RadioGroupProps, RadioOption, RadioProps,
    RadioRestyle, RadioSize, RadioSlotStyles, RadioStyles, RadioVariant,
};
pub use components::{ControlSize, DISABLED_CONTROL_OPACITY};
pub use components::collapsible::{
    Accordion, AccordionExpand, AccordionItem, AccordionLook, AccordionProps, AccordionSlotStyles, AccordionStyles,
    Collapsible, CollapsibleAppearance, CollapsibleChevron, CollapsibleChevronSide, CollapsibleLook, CollapsibleOpen,
    CollapsibleProps, CollapsibleSlotStyles, CollapsibleStyles, CollapsibleTrailing, CollapsibleTransition,
    COLLAPSIBLE_CHEVRON_PX,
};
pub use components::divider::{Divider, DividerAxis, DividerProps};
pub use components::field::{
    Adornment, Field, FieldAdorned, FieldAlign, FieldAppearance, FieldDimmed, FieldEdge, FieldPlacement, FieldProps,
    FieldRestyle,
    FieldRing, FieldSize, FieldSlotStyles, FieldStyles, FieldTone,
};
pub use components::icon_button::{
    IconButton, IconButtonProps, IconButtonRestyle, IconButtonSelected, IconButtonSize, IconButtonSlotStyles,
    IconButtonStyles, IconButtonVariant,
};
pub use components::modal::{
    modal_exit_ms, modal_max_height, Modal, ModalContent, ModalPresentation, ModalProps, ModalSection, ModalSlotStyles,
    ModalStyles, MODAL_EDGE_MARGIN, MODAL_MIN_HEIGHT_FIT, SHEET_MAX_HEIGHT_FRACTION,
};
pub use components::popover::{popover_shadow, Popover, PopoverProps, PopoverSlotStyles, PopoverStyles};
// The anchoring vocabulary of Popover / Menu / SubMenu / Tooltip / HoverCard props
// (`target = AnchorTarget::from(trigger)`, `side`, `align`), so an app
// anchoring an overlay needs no `runtime_core::primitives::portal` path.
pub use runtime_core::primitives::portal::{AnchorTarget, ElementAlign, ElementSide};
pub use components::progress::{
    Progress, ProgressCap, ProgressMode, ProgressMotion, ProgressProps, ProgressRestyle, ProgressSize,
    ProgressSlotStyles, ProgressStyles, ProgressVariant, PROGRESS_SWEEP_FRACTION,
};
pub use components::segmented_control::{
    SegmentOption, SegmentedControl, SegmentedControlBlock, SegmentedControlProps, SegmentedControlRestyle,
    SegmentedControlSelected, SegmentedControlSize, SegmentedControlSlotStyles, SegmentedControlStyles,
};
pub use components::select::{Select, SelectProps};
// Data/style types shared with Autocomplete.
pub use components::select::{
    SelectActive, SelectMulti, SelectOpen, SelectOption, SelectRestyle, SelectSize, SelectSlotStyles,
    SelectStyles,
};
pub use components::skeleton::{Skeleton, SkeletonProps, SkeletonWidth};
pub use components::slider::{
    Slider, SliderDimmed, SliderProps, SliderRestyle, SliderSize, SliderSlotStyles, SliderStyles, SliderVariant,
};
pub use components::spacer::{Spacer, SpacerProps};
pub use components::spinner::{Spinner, SpinnerProps, SpinnerSize};
pub use components::stack::{
    Stack, StackAlign, StackAxis, StackGap, StackJustify, StackPadding, StackProps,
};
pub use components::surface::{Surface, SurfaceColor, SurfaceProps};
pub use components::switch::{
    Switch, SwitchChecked, SwitchDimmed, SwitchProps, SwitchRestyle, SwitchSize, SwitchSlotStyles, SwitchStyles,
    SwitchVariant,
};
#[cfg(feature = "table")]
pub use components::table::{
    dragged_width, move_in_place, page_window_text, pager_count_text, rows_picker_matters, select_all_state,
    slide_offset, toggle_select_all, CardPresentation, CardSlot, CellAlign, CellPadding, CellTone, ColSpan, ColumnId,
    ColumnPin, ColumnResizeCallback, ColumnWidths, RowId, RowTone, SelectAllState, SelectRowLabel, SortState,
    RowDrag, RowRelease, Table, TableCards, TableCardsProps, TableCell, TableCellProps, TableColumn, TableDensity,
    TableEmpty, TableFooter, TableFooterProps, TableGroup, TableGroupProps, TableInset, TablePager, TablePagerProps,
    TableProps, TableRestyle, TableRow, TableRowProps, TableScroller, TableSlotStyles, TableStyles, TableTone, TableHeadEdge, TableVariant,
    // Every axis `TableStyles` declares, so an app restyle names a cell's
    // state in types (`s.body_cell().compound((TablePinned::Left,
    // TableRowHovered::Off), …)`) rather than `raw_compound` strings.
    TableAlign, TableAnchor, TableCellPadding, TableDivider, TableDrag, TableDragging, TableDropTarget, TableEdge,
    TableInsetLeft, TableInsetRight, TableInteractive, TablePinEdge, TablePinned, TablePlaced, TableRevealed,
    TableRowHovered, TableRowKind, TableScroll, TableSection, TableShown, TableSpan, TableStickyHeader,
    TableTextTone, TableTruncate, TableMode, TableCursor, TableRing,
    CellEdit, CellEditor, CellRef, CurrentCell, EnterMove, TableCells,
    VirtualRows,
    ACTIONS_COLUMN_WIDTH_PX, CARD_CELL_CAP,
    CARD_ESTIMATE_PX, CARD_GAP_PX, CARD_LOAD_AHEAD_PX, CARD_ROW_MIN_HEIGHT_PX, COLUMN_RESET_DOUBLE_CLICK_NS,
    COLUMN_RESIZE_MIN_PX, GRIP_COLUMN_WIDTH_PX, SELECT_ALL_NAME, SELECT_ALL_TEST_ID, SELECT_COLUMN_WIDTH_PX,
    SELECT_ROW_NAME, SELECT_ROW_TEST_ID,
};
pub use components::tabs::{Tab, TabIndicator, Tabs, TabsActive, TabsPad, TabsProps, TabsSlotStyles, TabsStyles};
pub use components::tag::{Tag, TagProps, TagRestyle, TagSize, TagSlotStyles, TagStyles, TagVariant};
pub use components::textarea::{Textarea, TextareaProps};
pub use components::toast::{
    dismiss_toast, push_standard_toast, push_tone_toast, push_toast, push_toast_node, push_toast_with, StandardToast,
    StandardToastProps, Toast, ToastAction, ToastCard, ToastCardProps, ToastClose, ToastEntry, ToastHost,
    ToastHostProps, ToastPlacement, ToastRender, ToastRestyle, ToastSlotStyles, ToastSpec, ToastStyles, ToastVariant,
};
pub use components::typography::{
    typography_kind, TextSpan, Typography, TypographyAlign, TypographyKind, TypographyProps, TypographyRestyle,
    TypographySlotStyles, TypographyStyles, TypographyTone, TypographyWeight, MONO_FONT_STACK,
};

// Historical note: an earlier `Btn` alias for `Button` existed because the
// `ui!` macro routed PascalCase `Button` straight to the framework's native
// `<button>` primitive. Primitives are now snake_case (`button`) and the
// `ui!` macro deliberately doesn't recognize PascalCase `Button` as a
// primitive, so `ui! { Button(...) }` dispatches to this component directly
// — no alias needed.

// The trait surface + built-in modifier ZSTs come from idea-theme.
// Re-exported at the crate root so apps can write
// `use idea_ui::{tone, variant, size, shape, typography_kind}` for
// the namespaces.
pub use idea_theme::extensible::{tone, ResolutionCtx, Tone, ToneRef, Variant};
// Registering an app's own tone, so `idea_ui` alone is enough to add one
// (`register_tone(Brand)` at boot; a theme lists them in `app_theme!`).
pub use idea_theme::extensible::{register_tone, registered_tones};
pub use modifiers::{shape, size, variant};
// Macros from idea-theme. `#[macro_export]` macros live at the
// defining crate's root; re-exported here for convenience: `tone!`
// declares an app tone, `app_theme!` bundles an app theme.
pub use idea_theme::{app_theme, color_token, tone};


// The host functions remote code calling idea-ui's global functions needs:
// an app hosting remote components adds them to its allowlist
// (`remote_host::remote::install_with(wasm, idea_ui::host_fns())`). A bundle
// that calls one the app doesn't list is refused at load, naming it.
runtime_vocabulary::__remote_guest_split! {
    bundle: {}
    app: {
        runtime_vocabulary::__remote_enabled! {
            /// idea-ui's host functions, for the app's allowlist: the theme
            /// scheme switch and the toast queue.
            pub fn host_fns() -> Vec<runtime_vocabulary::remote::HostFnDef> {
                vec![
                    idea_theme::theme::set_idea_color_scheme::export(),
                    components::toast::push_tone_toast::export(),
                    components::toast::push_standard_toast::export(),
                    components::toast::dismiss_toast::export(),
                ]
            }
        }
    }
}
