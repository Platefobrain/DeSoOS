// desogui::theme – the colours of DeSo OS (those of decodesoft.pl: its wiki and forum).  windowd
// draws the desktop, the frames and the title bars with them; a program that uses them for its
// own content matches the rest.  Pixels are 0x00RRGGBB, as everywhere in desogui.

/// The desktop.
pub const BACKGROUND: u32 = 0x00_1E_1E_1E;
/// A program's own background (what fills its window).
pub const PANEL: u32 = 0x00_1D_1D_1D;
/// A darker surface (a field, a list, a row).
pub const PANEL_DARK: u32 = 0x00_19_19_19;
/// A title bar (with a 5 px mark on its left: ACCENT when focused, BORDER when not).
pub const TITLE_BAR: u32 = 0x00_1B_1B_1B;
/// A window's frame and the line under its title bar – subtle, but seen on the desktop.
pub const FRAME: u32 = 0x00_2B_2B_2B;
/// Lines and edges that must be seen; the mark of an unfocused title bar.
pub const BORDER: u32 = 0x00_40_40_40;
/// The accent: the mark of the focused title bar, what is selected or can be clicked.
pub const ACCENT: u32 = 0x00_00_7F_D0;
/// The close cross under the cursor; what removes or ends something.
pub const DANGER: u32 = 0x00_BC_2A_4D;
/// Bright text (the X on a red cross, big headings).
pub const TEXT: u32 = 0x00_FF_FF_FF;
/// Normal text, the title of the focused window.
pub const TEXT_DIM: u32 = 0x00_C7_C7_C7;
/// Quiet text, the title of an unfocused window.
pub const TEXT_MUTED: u32 = 0x00_80_80_80;
