//! Types shared by the program and the modules it hosts that may be built apart from it
//! (co-op's live DLL): the overlay's panels, the settings menu's other page and a hook's
//! saved registers. Plain data, no statics, no dependencies.

pub mod panel {
    //! A panel of text the overlay draws.

    /// The colour of a span of text.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Tone {
        Heading,
        Text,
        Dim,
        /// A value as it stands.
        Value,
        /// A value fixed elsewhere (by the environment).
        Fixed,
        /// "Takes effect at once".
        Now,
        /// "Takes effect at the next start".
        Later,
        /// A colour of its own (the performance panel's memory pools).
        Rgb([u8; 3]),
    }

    /// What a row is, which sets its height and its background.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Band {
        Plain,
        /// The panel's title row.
        Title,
        /// The row the cursor is on.
        Selected,
        /// A thin row with a line across.
        Rule,
        /// A bar graph across the row, oldest bar first, the newest against
        /// the right margin: each bar's height (255 the row's) and colour.
        /// Its spans are not drawn.
        Bars(Vec<(u8, Tone)>),
        /// A row of two lines' height whose first span is drawn at twice the
        /// size (each of its characters takes two columns); the other spans
        /// stand on its baseline.
        Head,
        /// A thin bar across the row, `thick` pixels high before scaling, a
        /// pixel below the row's top: a dim track, the parts laid on it from
        /// the left (each's length in 65,535ths of the track, and its colour),
        /// and a light mark across the row's height at `mark` (the same
        /// scale). The row is three pixels higher than the bar. Its spans are
        /// not drawn.
        Meter {
            parts: Vec<(u16, [u8; 3])>,
            mark: Option<u16>,
            thick: u8,
        },
        /// A picture of dots, `tall` pixels high before scaling, as wide as the panel's text:
        /// each dot's centre from the canvas's top left (pixels before scaling), size and
        /// colour; later dots over earlier ones. Its spans are not drawn.
        Canvas {
            tall: u16,
            dots: Vec<Dot>,
        },
    }

    /// A square dot on a [`Band::Canvas`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Dot {
        pub x: u16,
        pub y: u16,
        /// Its side, pixels before scaling (at least 1).
        pub size: u8,
        pub colour: [u8; 3],
    }

    /// Text at a column of the panel's grid.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Span {
        pub column: u16,
        pub text: String,
        pub tone: Tone,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub struct Row {
        pub band: Band,
        pub spans: Vec<Span>,
    }

    /// A panel: rows of spans on a grid `columns` characters wide (what is
    /// past the edge is cut).
    #[derive(Debug, Clone, PartialEq)]
    pub struct Panel {
        pub columns: u16,
        pub rows: Vec<Row>,
    }
}

pub mod page {
    //! The settings menu's other page (co-op's).

    use crate::panel::Tone;

    /// A page of the menu that another part of the program fills (co-op's, which
    /// this crate does not link): what it shows, asked again about four times a
    /// second while it is the page shown, and what is done with its rows.
    #[derive(Clone, Copy)]
    pub struct OtherPage {
        /// The page as it stands now.
        pub view: fn() -> PageView,
        /// Row `label` acted on. What came of it is in a later view's note.
        pub act: fn(label: &str, act: PageAct),
    }

    /// What is done with a row of the other page.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum PageAct {
        /// Enter on a button.
        Press,
        /// A pick of a choice set (its text).
        Pick(String),
        /// Text typed into a typed row, Enter at its end.
        Typed(String),
    }

    /// The other page as it stands.
    #[derive(Debug, Clone, Default, PartialEq)]
    pub struct PageView {
        /// The line under the tabs.
        pub about: String,
        pub rows: Vec<PageRow>,
        /// A line for the bottom of the panel (what an act came to), in place of
        /// the selected row's state.
        pub note: Option<(String, Tone)>,
    }

    /// A row of the other page.
    #[derive(Debug, Clone, PartialEq)]
    pub struct PageRow {
        pub label: String,
        pub kind: PageKind,
        pub tone: Tone,
        /// The right column: when a change takes effect, or a word of state.
        pub when: (&'static str, Tone),
        /// The lines under the list for the selected row.
        pub about: String,
        pub effect: (String, Tone),
        pub state: String,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub enum PageKind {
        /// A heading over the rows after it; never selected.
        Heading,
        /// Read only: its value.
        Info(String),
        /// Enter does it: what shows as its value (empty: "Enter").
        Button(String),
        /// One of `picks`, the one at `at` now: Enter, Left/Right, Enter.
        Choice { picks: Vec<String>, at: usize },
        /// Enter, then text typed on the keyboard, then Enter.
        Typed,
    }
}

pub mod regs {
    //! A call hook's saved registers.

    /// The general registers as the thunk saved them, lowest address first;
    /// `ret` is the return address on the stack (writable: see the module).
    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    pub struct Regs {
        pub r11: u64,
        pub r10: u64,
        pub r9: u64,
        pub r8: u64,
        pub rdx: u64,
        pub rcx: u64,
        pub rax: u64,
        pub flags: u64,
        pub ret: u64,
    }

    /// Called before the hooked code, with the saved registers.
    pub type Before = unsafe extern "C" fn(*mut Regs);
}
