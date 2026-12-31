//! Editor marks. Paths use a 24 by 24 view box.

/// Marks of the interface, in the same line style as the tool icons of the catalog.
/// They are those of `ui/src/lib/components/studio/Icon.svelte`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Eye,
    ClosedEye,
    Lock,
    Unlock,
    AlphaLock,
    Add,
    Duplicate,
    Merge,
    Trash,
    Mask,
    Down,
    Up,
    Right,
    Swap,
    Undo,
    Redo,
    Close,
    Search,
    Frame,
    Graph,
    Reset,
    /// Two lines to take a row by.
    Grip,
    /// A lamp that shines alone.
    Solo,
    Camera,
}
impl Mark {
    pub const fn path(self) -> &'static str {
        match self {
            Self::Eye => {
                "M2.5 12 C6 6 18 6 21.5 12 C18 18 6 18 2.5 12 Z M12 9 C16 9 16 15 12 15 C8 15 8 9 12 9 Z"
            }
            Self::ClosedEye => {
                "M2.5 11 C6 16 18 16 21.5 11 M6 14 L4 17 M12 15.5 L12 19 M18 14 L20 17"
            }
            Self::Lock => {
                "M6 11 L18 11 L18 20 L6 20 Z M8.5 11 L8.5 8 C8.5 3.5 15.5 3.5 15.5 8 L15.5 11"
            }
            Self::Unlock => "M6 11 L18 11 L18 20 L6 20 Z M8.5 11 L8.5 7 C8.5 3 15 3 15.5 6",
            Self::AlphaLock => {
                "M4 4 L20 4 L20 20 L4 20 Z M4 12 L20 12 M12 4 L12 20 M4 8 L12 8 M12 16 L20 16 M8 4 L8 12 M16 12 L16 20"
            }
            Self::Add => "M12 5 L12 19 M5 12 L19 12",
            Self::Duplicate => "M8 8 L20 8 L20 20 L8 20 Z M16 8 L16 4 L4 4 L4 16 L8 16",
            Self::Merge => "M12 3 L12 13 M8 9.5 L12 13.5 L16 9.5 M4 18 L20 18",
            Self::Trash => "M5 7 L19 7 M9 7 L9 4 L15 4 L15 7 M7 7 L8 20 L16 20 L17 7",
            Self::Mask => {
                "M4 5 L20 5 L20 19 L4 19 Z M12 8 C17.5 8 17.5 16 12 16 C6.5 16 6.5 8 12 8 Z"
            }
            Self::Down => "M7 10 L12 15 L17 10",
            Self::Up => "M7 14 L12 9 L17 14",
            Self::Right => "M10 7 L15 12 L10 17",
            Self::Swap => "M8 5 L4 9 L8 13 M4 9 L16 9 M16 11 L20 15 L16 19 M20 15 L8 15",
            Self::Undo => "M9 5 L4 10 L9 15 M4 10 L14 10 C21 10 21 19 14 19 L10 19",
            Self::Redo => "M15 5 L20 10 L15 15 M20 10 L10 10 C3 10 3 19 10 19 L14 19",
            Self::Close => "M6 6 L18 18 M18 6 L6 18",
            Self::Search => {
                "M10.5 5 C17.5 5 17.5 16 10.5 16 C3.5 16 3.5 5 10.5 5 Z M14.7 14.7 L20 20"
            }
            Self::Frame => {
                "M4 9 L4 4 L9 4 M15 4 L20 4 L20 9 M20 15 L20 20 L15 20 M9 20 L4 20 L4 15 M9 9 L15 9 L15 15 L9 15 Z"
            }
            Self::Graph => {
                "M3 5 L9 5 L9 10 L3 10 Z M15 14 L21 14 L21 19 L15 19 Z M9 7.5 C14 7.5 10 16.5 15 16.5"
            }
            Self::Reset => "M6 6 L6 11 L11 11 M6.5 10.5 C9 4 19 5 19 12.5 C19 20 8.5 21 6 15",
            Self::Grip => "M6 9 L18 9 M6 15 L18 15",
            Self::Solo => {
                "M12 8 C17 8 17 16 12 16 C7 16 7 8 12 8 Z M12 2.5 L12 5 M12 19 L12 21.5 M2.5 12 L5 12 M19 12 L21.5 12 M5.3 5.3 L7 7 M17 17 L18.7 18.7 M18.7 5.3 L17 7 M7 17 L5.3 18.7"
            }
            Self::Camera => "M3 7 L15 7 L15 18 L3 18 Z M15 11 L21 8 L21 17 L15 14",
        }
    }
}
