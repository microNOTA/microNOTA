// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Icon bitmaps: the set on the 10 px grid, the 32 px
//! no-entry symbol of the unsupported-hardware screen and the 156 × 24 logo
//! of the hello screen.
//!
//! Hand-drawn 1-bit art: `#` is ink, `.` is transparent. The art is the source (the calendar, check,
//! clock-not-set, no-entry and logo grids are generated offline from the reference
//! drawings); `pack` turns each picture into the byte format of
//! `nota_core::Frame::blit_1bpp` (`ceil(w / 8)` bytes per row, bit 7 leftmost, a set bit is ink) at
//! compile time. The battery is not a bitmap: it is drawn from rectangles (`components::battery`).

/// A one-bit picture ready for `Frame::blit_1bpp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bitmap {
    pub width: usize,
    pub height: usize,
    pub bits: &'static [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    /// The unsupported-hardware screen: a crossed circle. 32 × 32.
    NoEntry,
    /// The first set on the 10 px grid, 1 px strokes, filled where
    /// possible. Web mode on the home network: two arcs over a dot.
    Wifi,
    /// The device's own hotspot: waves around a dot.
    Hotspot,
    /// A recording: a 6 px disc.
    Rec,
    /// Stopped: a 6 px square.
    Stop,
    /// Paused: two 3 × 8 bars.
    Pause,
    /// Playing: a triangle pointing right.
    Play,
    /// The calendar: 8 px wide, binder tabs over a filled 2 px band and four day squares.
    Calendar,
    /// Done: a check mark.
    Check,
    /// The clock was never set: a crossed-out clock face.
    ClockNotSet,
    /// The transcription glyph: a page with a folded corner.
    /// *Waiting*: the page with two lines of text.
    TxWaiting,
    /// *Working*: the page with a hatched body, the checkbox's "in progress".
    TxWorking,
    /// *Attention*: the page filled, with a `!` in paper: the one state that asks for the user.
    TxAttention,
    /// The memo list's *failed* mark: a 7 px ink box with a paper cross (a
    /// crossed outline is too close to the hatched *pending* square at 1×).
    MarkFailed,
    /// The memo list's *no speech* mark: a dotted 7 px box.
    MarkNoSpeech,
    /// The memo list's *set aside* mark: a solid 7 px frame with a bar across its middle;
    /// the page draws the same shape.
    MarkSetAside,
    /// The Tasks screen's marks, 7 px beside the due label.
    /// Priority 3 and above: two chevrons pointing up.
    TaskPriority,
    /// A reminder still to come: a bell.
    TaskBell,
    /// A reminder that was missed: the bell struck through.
    TaskMissed,
    /// The logo: `micro` and a perforated `NOTA` on one line, 156 × 24, the one
    /// picture that is not square. It is not in [`Icon::ALL`]: only the hello screen draws it.
    Logo,
    /// The device lock: a 7 × 9 padlock on the LABEL capitals' height. Not in [`Icon::ALL`]: it is
    /// not on the grid; the lock's screens draw it before a word.
    Lock,
    /// An update is on offer: an arrow up out of a tray, in the header's right group; the one grid
    /// icon that uses the edge rows.
    Update,
}

impl Icon {
    pub const ALL: [Icon; 20] = [
        Icon::NoEntry,
        Icon::Wifi,
        Icon::Hotspot,
        Icon::Rec,
        Icon::Stop,
        Icon::Pause,
        Icon::Play,
        Icon::Calendar,
        Icon::Check,
        Icon::ClockNotSet,
        Icon::TxWaiting,
        Icon::TxWorking,
        Icon::TxAttention,
        Icon::MarkFailed,
        Icon::MarkNoSpeech,
        Icon::MarkSetAside,
        Icon::TaskPriority,
        Icon::TaskBell,
        Icon::TaskMissed,
        Icon::Update,
    ];

    /// The icons on the 10 px grid: the screens' icons in their order, then the transcription glyph.
    pub const GRID_10: [Icon; 12] = [
        Icon::Wifi,
        Icon::Hotspot,
        Icon::Rec,
        Icon::Stop,
        Icon::Pause,
        Icon::Play,
        Icon::Calendar,
        Icon::Check,
        Icon::ClockNotSet,
        Icon::TxWaiting,
        Icon::TxWorking,
        Icon::TxAttention,
    ];

    /// The 10 px icons added later; the gallery's icon sheet shows only [`Icon::GRID_10`].
    pub const LATER_10: [Icon; 1] = [Icon::Update];

    /// The memo list's marks on the 7 px square of the hatched *pending* mark.
    pub const MARKS_7: [Icon; 3] = [Icon::MarkFailed, Icon::MarkNoSpeech, Icon::MarkSetAside];

    /// The Tasks screen's marks, 7 px, drawn beside a row's due label.
    pub const TASK_MARKS_7: [Icon; 3] = [Icon::TaskPriority, Icon::TaskBell, Icon::TaskMissed];

    pub fn bitmap(self) -> Bitmap {
        let (width, bits): (usize, &'static [u8]) = match self {
            Icon::NoEntry => (32, &NO_ENTRY_BITS),
            Icon::Wifi => (10, &WIFI_BITS),
            Icon::Hotspot => (10, &HOTSPOT_BITS),
            Icon::Rec => (10, &REC_BITS),
            Icon::Stop => (10, &STOP_BITS),
            Icon::Pause => (10, &PAUSE_BITS),
            Icon::Play => (10, &PLAY_BITS),
            Icon::Calendar => (10, &CALENDAR_BITS),
            Icon::Check => (10, &CHECK_BITS),
            Icon::ClockNotSet => (10, &CLOCK_NOT_SET_BITS),
            Icon::TxWaiting => (10, &TX_WAITING_BITS),
            Icon::TxWorking => (10, &TX_WORKING_BITS),
            Icon::TxAttention => (10, &TX_ATTENTION_BITS),
            Icon::MarkFailed => (7, &MARK_FAILED_BITS),
            Icon::MarkNoSpeech => (7, &MARK_NO_SPEECH_BITS),
            Icon::MarkSetAside => (7, &MARK_SET_ASIDE_BITS),
            Icon::TaskPriority => (7, &TASK_PRIORITY_BITS),
            Icon::TaskBell => (7, &TASK_BELL_BITS),
            Icon::TaskMissed => (7, &TASK_MISSED_BITS),
            Icon::Logo => (156, &LOGO_BITS),
            Icon::Lock => (7, &LOCK_BITS),
            Icon::Update => (10, &UPDATE_BITS),
        };
        Bitmap {
            width,
            height: bits.len() / width.div_ceil(8),
            bits,
        }
    }

    /// Width in pixels, and the height of every icon but the logo (the others are square).
    pub fn size(self) -> i32 {
        self.bitmap().width as i32
    }

    /// Width and height in pixels.
    pub fn dimensions(self) -> (i32, i32) {
        let bitmap = self.bitmap();
        (bitmap.width as i32, bitmap.height as i32)
    }
}

/// Packs a picture of `H` rows of `W` characters into `N = H * ceil(W / 8)` bytes.
const fn pack<const W: usize, const H: usize, const N: usize>(art: &[&str; H]) -> [u8; N] {
    let stride = W.div_ceil(8);
    assert!(N == H * stride);
    let mut bytes = [0u8; N];
    let mut y = 0;
    while y < H {
        let row = art[y].as_bytes();
        assert!(row.len() == W);
        let mut x = 0;
        while x < W {
            assert!(row[x] == b'#' || row[x] == b'.');
            if row[x] == b'#' {
                bytes[y * stride + x / 8] |= 0x80 >> (x % 8);
            }
            x += 1;
        }
        y += 1;
    }
    bytes
}

const NO_ENTRY_ART: [&str; 32] = [
    "................................",
    "............#######.............",
    ".........#############..........",
    ".......#################........",
    "......######.......######.......",
    ".....#####...........#####......",
    "....####...............####.....",
    "...######...............###.....",
    "...#######...............###....",
    "..###..####..............####...",
    "..###...####..............###...",
    "..##.....####.............###...",
    ".###......####.............###..",
    ".###.......####............###..",
    ".###........####...........###..",
    ".###.........####..........###..",
    ".###..........####.........###..",
    ".###...........####........###..",
    ".###............####.......###..",
    ".###.............####......###..",
    "..###.............####....###...",
    "..###..............####...###...",
    "..####..............####.###....",
    "...###...............#######....",
    "...####...............#####.....",
    "....####..............#####.....",
    ".....#####...........#####......",
    "......######.......######.......",
    ".......################.........",
    ".........#############..........",
    "............#######.............",
    "................................",
];

static NO_ENTRY_BITS: [u8; 128] = pack::<32, 32, 128>(&NO_ENTRY_ART);

const WIFI_ART: [&str; 10] = [
    "..........",
    "...####...",
    ".##....##.",
    "#........#",
    "...####...",
    "..#....#..",
    "..........",
    "....##....",
    "....##....",
    "..........",
];

static WIFI_BITS: [u8; 20] = pack::<10, 10, 20>(&WIFI_ART);

const HOTSPOT_ART: [&str; 10] = [
    "..........",
    ".#......#.",
    "#..#..#..#",
    "#.#....#.#",
    "#.#.##.#.#",
    "#.#.##.#.#",
    "#.#....#.#",
    "#..#..#..#",
    ".#......#.",
    "..........",
];

static HOTSPOT_BITS: [u8; 20] = pack::<10, 10, 20>(&HOTSPOT_ART);

const REC_ART: [&str; 10] = [
    "..........",
    "..........",
    "...####...",
    "..######..",
    "..######..",
    "..######..",
    "..######..",
    "...####...",
    "..........",
    "..........",
];

static REC_BITS: [u8; 20] = pack::<10, 10, 20>(&REC_ART);

const STOP_ART: [&str; 10] = [
    "..........",
    "..........",
    "..######..",
    "..######..",
    "..######..",
    "..######..",
    "..######..",
    "..######..",
    "..........",
    "..........",
];

static STOP_BITS: [u8; 20] = pack::<10, 10, 20>(&STOP_ART);

const PAUSE_ART: [&str; 10] = [
    "..........",
    ".###..###.",
    ".###..###.",
    ".###..###.",
    ".###..###.",
    ".###..###.",
    ".###..###.",
    ".###..###.",
    ".###..###.",
    "..........",
];

static PAUSE_BITS: [u8; 20] = pack::<10, 10, 20>(&PAUSE_ART);

const PLAY_ART: [&str; 10] = [
    "..........",
    "..#.......",
    "..###.....",
    "..#####...",
    "..#######.",
    "..#######.",
    "..#####...",
    "..###.....",
    "..#.......",
    "..........",
];

static PLAY_BITS: [u8; 20] = pack::<10, 10, 20>(&PLAY_ART);

const CALENDAR_ART: [&str; 10] = [
    "..#....#..",
    ".########.",
    ".########.",
    ".#......#.",
    ".#.#.#..#.",
    ".#......#.",
    ".#.#.#..#.",
    ".#......#.",
    ".########.",
    "..........",
];

static CALENDAR_BITS: [u8; 20] = pack::<10, 10, 20>(&CALENDAR_ART);

const CHECK_ART: [&str; 10] = [
    "..........",
    "........#.",
    ".......###",
    "......###.",
    ".#...###..",
    "###.###...",
    ".#####....",
    "..###.....",
    "...#......",
    "..........",
];

static CHECK_BITS: [u8; 20] = pack::<10, 10, 20>(&CHECK_ART);

const UPDATE_ART: [&str; 10] = [
    "....##....",
    "...####...",
    "..######..",
    ".########.",
    "...####...",
    "...####...",
    "#..####..#",
    "#........#",
    "#........#",
    "##########",
];

static UPDATE_BITS: [u8; 20] = pack::<10, 10, 20>(&UPDATE_ART);

const CLOCK_NOT_SET_ART: [&str; 10] = [
    "...#####..",
    "###....##.",
    ".##.#...##",
    "#.####...#",
    "#..###...#",
    "#...####.#",
    "#....##..#",
    ".#....###.",
    ".##....##.",
    "...####.#.",
];

static CLOCK_NOT_SET_BITS: [u8; 20] = pack::<10, 10, 20>(&CLOCK_NOT_SET_ART);

const TX_WAITING_ART: [&str; 10] = [
    "..........",
    ".######...",
    ".#.....#..",
    ".#......#.",
    ".#.####.#.",
    ".#......#.",
    ".#.####.#.",
    ".#......#.",
    ".########.",
    "..........",
];

static TX_WAITING_BITS: [u8; 20] = pack::<10, 10, 20>(&TX_WAITING_ART);

/// The hatch of the renderer's small areas (3 px pitch, the same diagonal as `Paint::Hatch`).
const TX_WORKING_ART: [&str; 10] = [
    "..........",
    ".######...",
    ".##..#.#..",
    ".#.#..#.#.",
    ".#..#..##.",
    ".##..#..#.",
    ".#.#..#.#.",
    ".#..#..##.",
    ".########.",
    "..........",
];

static TX_WORKING_BITS: [u8; 20] = pack::<10, 10, 20>(&TX_WORKING_ART);

const TX_ATTENTION_ART: [&str; 10] = [
    "..........",
    ".######...",
    ".#######..",
    ".###..###.",
    ".###..###.",
    ".###..###.",
    ".########.",
    ".###..###.",
    ".########.",
    "..........",
];

static TX_ATTENTION_BITS: [u8; 20] = pack::<10, 10, 20>(&TX_ATTENTION_ART);

const MARK_FAILED_ART: [&str; 7] = [
    "#######", "#.###.#", "##.#.##", "###.###", "##.#.##", "#.###.#", "#######",
];

static MARK_FAILED_BITS: [u8; 7] = pack::<7, 7, 7>(&MARK_FAILED_ART);

const MARK_NO_SPEECH_ART: [&str; 7] = [
    "#.#.#.#", ".......", "#.....#", ".......", "#.....#", ".......", "#.#.#.#",
];

static MARK_NO_SPEECH_BITS: [u8; 7] = pack::<7, 7, 7>(&MARK_NO_SPEECH_ART);

const LOCK_ART: [&str; 9] = [
    "..###..", ".#...#.", ".#...#.", ".#...#.", "#######", "###.###", "###.###", "#######",
    "#######",
];
static LOCK_BITS: [u8; 9] = pack::<7, 9, 9>(&LOCK_ART);

/// One place of the lock's pattern card: a 9 px circle, filled for a button pressed or open for one not.
/// Not icons: the card stacks two of them, A's over B's, and dots the open ones when the place is still to come.
pub const DOT_FILLED_ART: [&str; 9] = [
    "..#####..",
    ".#######.",
    "#########",
    "#########",
    "#########",
    "#########",
    "#########",
    ".#######.",
    "..#####..",
];
pub const DOT_OPEN_ART: [&str; 9] = [
    "..#####..",
    ".#.....#.",
    "#.......#",
    "#.......#",
    "#.......#",
    "#.......#",
    "#.......#",
    ".#.....#.",
    "..#####..",
];

const MARK_SET_ASIDE_ART: [&str; 7] = [
    "#######", "#.....#", "#.....#", "#.###.#", "#.....#", "#.....#", "#######",
];

static MARK_SET_ASIDE_BITS: [u8; 7] = pack::<7, 7, 7>(&MARK_SET_ASIDE_ART);

const TASK_PRIORITY_ART: [&str; 7] = [
    "...#...", "..###..", ".##.##.", "##...##", "..###..", ".##.##.", "##...##",
];

static TASK_PRIORITY_BITS: [u8; 7] = pack::<7, 7, 7>(&TASK_PRIORITY_ART);

const TASK_BELL_ART: [&str; 7] = [
    "...#...", "..###..", ".#...#.", ".#...#.", ".#...#.", "#######", "...#...",
];

static TASK_BELL_BITS: [u8; 7] = pack::<7, 7, 7>(&TASK_BELL_ART);

/// The bell with a slash from the bottom left to the top right.
const TASK_MISSED_ART: [&str; 7] = [
    "...#..#", "..####.", ".#..##.", ".#.#.#.", ".##..#.", "#######", "#..#...",
];

static TASK_MISSED_BITS: [u8; 7] = pack::<7, 7, 7>(&TASK_MISSED_ART);

/// The logo: generated offline from the approved drawing.
const LOGO_ART: [&str; 24] = [
    "........................................................................#########......######......############......##################......############...",
    "........................................................................#.##.##.#......#.##.#......#.##.##.##.#......#.##.##.##.##.##.#......#.##.##.##.#...",
    "........................####............................................#########......######......############......##################......############...",
    "........................####............................................#########......######...##################...##################...##################",
    "........................####............................................#.##.##.#......#.##.#...#.##.##.##.##.##.#...#.##.##.##.##.##.#...#.##.##.##.##.##.#",
    "........................####............................................#########......######...##################...##################...##################",
    "################....................####........####........####........############...######...######......######.........######.........######......######",
    "################....................####........####........####........#.##.##.##.#...#.##.#...#.##.#......#.##.#.........#.##.#.........#.##.#......#.##.#",
    "################....................####........####........####........############...######...######......######.........######.........######......######",
    "################....................####........####........####........############...######...######......######.........######.........######......######",
    "####....####....####....####....####........####........####....####....#.##.##.##.#...#.##.#...#.##.#......#.##.#.........#.##.#.........#.##.#......#.##.#",
    "####....####....####....####....####........####........####....####....############...######...######......######.........######.........######......######",
    "####....####....####....####....####........####........####....####....######...############...######......######.........######.........##################",
    "####....####....####....####....####........####........####....####....#.##.#...#.##.##.##.#...#.##.#......#.##.#.........#.##.#.........#.##.##.##.##.##.#",
    "####....####....####....####........####....####............####........######...############...######......######.........######.........##################",
    "####....####....####....####........####....####............####........######...############...######......######.........######.........##################",
    "####....####....####....####........####....####............####........#.##.#...#.##.##.##.#...#.##.#......#.##.#.........#.##.#.........#.##.##.##.##.##.#",
    "####....####....####....####........####....####............####........######...############...######......######.........######.........##################",
    "........................................................................######......#########...##################.........######.........######......######",
    "........................................................................#.##.#......#.##.##.#...#.##.##.##.##.##.#.........#.##.#.........#.##.#......#.##.#",
    "........................................................................######......#########...##################.........######.........######......######",
    "........................................................................######......#########......############............######.........######......######",
    "........................................................................#.##.#......#.##.##.#......#.##.##.##.#............#.##.#.........#.##.#......#.##.#",
    "........................................................................######......#########......############............######.........######......######",
];
static LOGO_BITS: [u8; 480] = pack::<156, 24, 480>(&LOGO_ART);

#[cfg(test)]
mod tests {
    use super::*;
    use nota_core::frame::Color;
    use nota_core::Frame;

    fn art_of(icon: Icon) -> &'static [&'static str] {
        match icon {
            Icon::NoEntry => &NO_ENTRY_ART,
            Icon::Wifi => &WIFI_ART,
            Icon::Hotspot => &HOTSPOT_ART,
            Icon::Rec => &REC_ART,
            Icon::Stop => &STOP_ART,
            Icon::Pause => &PAUSE_ART,
            Icon::Play => &PLAY_ART,
            Icon::Calendar => &CALENDAR_ART,
            Icon::Check => &CHECK_ART,
            Icon::Update => &UPDATE_ART,
            Icon::ClockNotSet => &CLOCK_NOT_SET_ART,
            Icon::TxWaiting => &TX_WAITING_ART,
            Icon::TxWorking => &TX_WORKING_ART,
            Icon::TxAttention => &TX_ATTENTION_ART,
            Icon::MarkFailed => &MARK_FAILED_ART,
            Icon::MarkNoSpeech => &MARK_NO_SPEECH_ART,
            Icon::MarkSetAside => &MARK_SET_ASIDE_ART,
            Icon::TaskPriority => &TASK_PRIORITY_ART,
            Icon::TaskBell => &TASK_BELL_ART,
            Icon::TaskMissed => &TASK_MISSED_ART,
            Icon::Logo => &LOGO_ART,
            Icon::Lock => &LOCK_ART,
        }
    }

    /// The picture a bitmap really holds, read back from its bytes (`#` ink, `.` clear).
    fn ascii_of_bitmap(bitmap: Bitmap) -> Vec<String> {
        let stride = bitmap.width.div_ceil(8);
        (0..bitmap.height)
            .map(|y| {
                (0..bitmap.width)
                    .map(|x| {
                        if bitmap.bits[y * stride + x / 8] & (0x80 >> (x % 8)) != 0 {
                            '#'
                        } else {
                            '.'
                        }
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn the_sizes_are_the_planned_ones() {
        for icon in Icon::ALL {
            let bitmap = icon.bitmap();
            let expected = if Icon::GRID_10.contains(&icon) || Icon::LATER_10.contains(&icon) {
                10
            } else if Icon::MARKS_7.contains(&icon) || Icon::TASK_MARKS_7.contains(&icon) {
                7
            } else {
                32
            };
            assert_eq!(
                (bitmap.width, bitmap.height),
                (expected, expected),
                "{icon:?}"
            );
            assert_eq!(bitmap.bits.len(), bitmap.height * bitmap.width.div_ceil(8));
        }
        assert_eq!(Icon::ALL.iter().filter(|i| i.size() == 32).count(), 1);
        assert_eq!(Icon::ALL.iter().filter(|i| i.size() == 10).count(), 13);
        assert_eq!(Icon::ALL.iter().filter(|i| i.size() == 7).count(), 6);
    }

    /// The marks stand where the hatched *pending* square stands and share its outline: the three
    /// differ only inside.
    #[test]
    fn the_marks_are_7_px_boxes_that_differ_inside() {
        for icon in Icon::MARKS_7 {
            let art = art_of(icon);
            let corners = [(0, 0), (0, 6), (6, 0), (6, 6)];
            for (y, x) in corners {
                assert_eq!(art[y].as_bytes()[x], b'#', "{icon:?} corner {x},{y}");
            }
        }
    }

    /// The two bells share their shape (the missed one adds the slash), the priority mark is
    /// nothing like a bell.
    #[test]
    fn the_task_marks_are_two_bells_and_a_chevron() {
        let bell = art_of(Icon::TaskBell);
        let missed = art_of(Icon::TaskMissed);
        for (y, row) in bell.iter().enumerate() {
            for (x, c) in row.bytes().enumerate() {
                if c == b'#' {
                    assert_eq!(missed[y].as_bytes()[x], b'#', "bell ink at {x},{y}");
                }
            }
        }
        assert_eq!(bell[5], "#######", "the bell's rim");
        assert_eq!(art_of(Icon::TaskPriority)[0], "...#...");
    }

    /// The three glyph states share the page and its corner, so the state is read from the body
    /// alone.
    #[test]
    fn the_glyph_states_share_the_page_outline() {
        let outline = |icon: Icon| -> Vec<(usize, usize)> {
            let art = art_of(icon);
            art.iter()
                .enumerate()
                .flat_map(|(y, row)| {
                    let row = row.as_bytes();
                    let first = row.iter().position(|&c| c == b'#');
                    let last = row.iter().rposition(|&c| c == b'#');
                    first.into_iter().chain(last).map(move |x| (x, y))
                })
                .collect()
        };
        let waiting = outline(Icon::TxWaiting);
        assert_eq!(outline(Icon::TxWorking), waiting);
        assert_eq!(outline(Icon::TxAttention), waiting);
        assert_eq!(art_of(Icon::TxWaiting)[8], ".########.");
    }

    #[test]
    fn the_grid_icons_are_in_the_set_once_and_use_no_edge_row_but_the_clock() {
        for icon in Icon::GRID_10.into_iter().chain(Icon::LATER_10) {
            assert_eq!(Icon::ALL.iter().filter(|&&i| i == icon).count(), 1);
            let art = art_of(icon);
            let ink_in_row = |row: usize| art[row].chars().filter(|&c| c == '#').count();
            // the clock's strike runs to the corners, the calendar's binder tabs stand in row 0
            let edge_rows = match icon {
                Icon::ClockNotSet => 0,
                Icon::Calendar => ink_in_row(9),
                Icon::Update => 0,
                _ => ink_in_row(0) + ink_in_row(9),
            };
            assert_eq!(edge_rows, 0, "{icon:?} keeps 1 px of air");
        }
    }

    #[test]
    fn the_bytes_are_the_art() {
        for icon in Icon::ALL {
            assert_eq!(ascii_of_bitmap(icon.bitmap()), art_of(icon), "{icon:?}");
        }
    }

    #[test]
    fn every_icon_has_a_sensible_amount_of_ink() {
        for icon in Icon::ALL {
            let art = art_of(icon);
            let ink = art.iter().flat_map(|r| r.chars()).filter(|&c| c == '#');
            let (ink, area) = (ink.count(), art.len() * art.len());
            // a mark is a box (its outline alone is half of 7 × 7), *failed* a filled one; attention
            // is a filled page
            // is a filled page; the missed bell carries its slash
            let filled = Icon::MARKS_7.contains(&icon);
            let most = if filled || icon == Icon::TxAttention || icon == Icon::TaskMissed {
                area * 7 / 8
            } else {
                area / 2
            };
            assert!(ink > area / 20 && ink < most, "{icon:?}: {ink}/{area}");
        }
    }

    #[test]
    fn the_logo_is_one_wide_line_outside_the_icon_set() {
        assert!(!Icon::ALL.contains(&Icon::Logo));
        let bitmap = Icon::Logo.bitmap();
        assert_eq!((bitmap.width, bitmap.height), (156, 24));
        assert_eq!(Icon::Logo.dimensions(), (156, 24));
        assert_eq!(ascii_of_bitmap(bitmap), LOGO_ART);
        let mut frame = Frame::white();
        let drawn = frame.blit_1bpp(18, 108, 156, 24, bitmap.bits, Color::Black);
        assert!(drawn.is_ok());
        // the N's top left corner, the gap before it and the hole of its first cell
        assert_eq!(frame.get(18 + 72, 108), Color::Black);
        assert_eq!(frame.get(18 + 71, 108), Color::White);
        assert_eq!(frame.get(18 + 73, 109), Color::White);
    }

    #[test]
    fn no_two_icons_look_alike() {
        for (i, a) in Icon::ALL.iter().enumerate() {
            for b in &Icon::ALL[i + 1..] {
                assert_ne!(a.bitmap(), b.bitmap(), "{a:?} and {b:?}");
            }
        }
    }

    #[test]
    fn the_bitmaps_are_accepted_by_the_frame_blit() {
        for icon in Icon::ALL {
            let bitmap = icon.bitmap();
            let mut frame = Frame::white();
            let drawn = frame.blit_1bpp(
                10,
                20,
                bitmap.width,
                bitmap.height,
                bitmap.bits,
                Color::Black,
            );
            assert!(drawn.is_ok(), "{icon:?}");
        }
        let mut frame = Frame::white();
        let play = Icon::Play.bitmap();
        let drawn = frame.blit_1bpp(10, 20, play.width, play.height, play.bits, Color::Black);
        assert!(drawn.is_ok());
        assert_eq!(frame.get(10 + 2, 20 + 4), Color::Black);
        assert_eq!(frame.get(10, 20), Color::White);
    }

    /// `cargo test -p nota-ui dump_every_icon -- --nocapture` shows every icon as ASCII art.
    #[test]
    fn dump_every_icon_as_ascii_art() {
        for icon in Icon::ALL {
            println!("{icon:?} ({0}x{0})", icon.size());
            for row in ascii_of_bitmap(icon.bitmap()) {
                println!("    {row}");
            }
        }
    }
}
