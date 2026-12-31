// SPDX-License-Identifier: MIT OR Apache-2.0
//! Named boolean-like switches shared across the TUI crate boundary.

/// Whether a surface paints a transparent background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transparency {
    /// Background stays transparent.
    Transparent,
    /// Background paints an opaque surface.
    Opaque,
}

impl Transparency {
    /// Whether the surface is transparent.
    #[must_use]
    pub const fn is_transparent(self) -> bool {
        matches!(self, Self::Transparent)
    }
}

impl From<bool> for Transparency {
    fn from(transparent: bool) -> Self {
        if transparent {
            Self::Transparent
        } else {
            Self::Opaque
        }
    }
}

/// Whether selecting text copies it immediately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyOnSelect {
    /// Release copies the selection.
    Enabled,
    /// Copying stays an explicit action.
    Disabled,
}

impl CopyOnSelect {
    /// Whether copy-on-select is enabled.
    #[must_use]
    pub const fn is_enabled(self) -> bool {
        matches!(self, Self::Enabled)
    }
}

impl From<bool> for CopyOnSelect {
    fn from(copy: bool) -> Self {
        if copy { Self::Enabled } else { Self::Disabled }
    }
}

/// Default expansion state of a REPL cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellDefault {
    /// Expanded unless the view says otherwise.
    Open,
    /// Collapsed unless the view says otherwise.
    Closed,
}

impl CellDefault {
    /// Whether the default is expanded.
    #[must_use]
    pub const fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }
}

impl From<bool> for CellDefault {
    fn from(open: bool) -> Self {
        if open { Self::Open } else { Self::Closed }
    }
}

/// Whether top tabs carry a numeric prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabNumbering {
    /// Tabs show their numeric index.
    Numbered,
    /// Tabs omit the numeric index.
    Plain,
}

impl TabNumbering {
    /// Whether tabs are numbered.
    #[must_use]
    pub const fn is_numbered(self) -> bool {
        matches!(self, Self::Numbered)
    }
}

impl From<bool> for TabNumbering {
    fn from(numbered: bool) -> Self {
        if numbered {
            Self::Numbered
        } else {
            Self::Plain
        }
    }
}

/// Whether the composer cursor query clamps to the input box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorClamp {
    /// Clamp hits outside the composer to its nearest edge.
    Clamped,
    /// Off-composer hits report no cursor.
    Unclamped,
}

impl CursorClamp {
    /// Whether clamping is enabled.
    #[must_use]
    pub const fn is_clamped(self) -> bool {
        matches!(self, Self::Clamped)
    }
}

impl From<bool> for CursorClamp {
    fn from(clamp: bool) -> Self {
        if clamp {
            Self::Clamped
        } else {
            Self::Unclamped
        }
    }
}
