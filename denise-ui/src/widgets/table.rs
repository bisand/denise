//! Columns of cells under a pinned header.

use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use denise::Pen;
use denise::icon::Icon;
use denise::{
    Color, ElementState, InputEvent, KeyCode, Modifiers, Point, PointerButton, Radius, Rect, Role,
    Size, Theme,
};
use denise_text::TextStyle;

use crate::widget::{
    Event, EventCtx, Handled, MeasureCtx, Measured, Offer, PaintCtx, VisualState, Widget,
};
use crate::widgets::describe::{
    Describe, DynDescribe, Group, Mismatch, Payload, Property, PropertyKind, ROLES, Value,
};
use crate::widgets::style::{
    Align, ClickPair, Intent, RowKind, draw_aligned, elided, fitting, focus_ring, hovered_row,
    interactive_pair, muted, row_colors, soft_row_colors, tint,
};

/// The scroll thumb's width, and the gap between it and the rows.
const THUMB: i32 = 3;

/// One column: a title, a width, and how its cells align.
///
/// ```
/// # use denise_ui::widgets::Column;
/// Column::new("Navn", 190);
/// Column::flex("Rolle");
/// Column::new("Alder", 60).align_end();  // numbers align on their ends
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    title: String,
    /// `None` shares whatever the fixed columns leave.
    width: Option<i32>,
    align: Align,
    muted: bool,
}

impl Column {
    /// A column of `width` pixels.
    pub fn new(title: impl Into<String>, width: i32) -> Self {
        Self {
            title: title.into(),
            width: Some(width.max(0)),
            align: Align::Start,
            muted: false,
        }
    }

    /// A column that takes an equal share of whatever the fixed ones leave.
    pub fn flex(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            width: None,
            align: Align::Start,
            muted: false,
        }
    }

    /// Aligns this column's cells — and its title — at the trailing edge.
    /// For numbers, which compare by their ends.
    pub fn align_end(mut self) -> Self {
        self.align = Align::End;
        self
    }

    /// Draws this column's cells fainter than the rest: for what is said about
    /// a row, beside what it is.
    pub fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    /// Centres this column's cells and title.
    pub fn align_center(mut self) -> Self {
        self.align = Align::Center;
        self
    }

    /// The title drawn in the header.
    #[inline]
    pub fn title(&self) -> &str {
        &self.title
    }
}

impl From<&str> for Column {
    /// A bare string is a flex column, so the common case needs no builder.
    fn from(title: &str) -> Self {
        Self::flex(title)
    }
}

/// Which way a sorted column runs. See [`Table::set_sorted`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortOrder {
    /// Smallest first; the marker points up.
    Ascending,
    /// Largest first; the marker points down.
    Descending,
}

/// Rows of cells under a pinned header, one of them selected, or
/// [several](Table::multi_select).
///
/// ```
/// # use denise_ui::widgets::{Column, Table};
/// # struct Record { name: String, role: String }
/// # let records: Vec<Record> = Vec::new();
/// enum Message { Pick(usize), Open(usize) }
/// Table::new([Column::new("Navn", 190), Column::flex("Rolle")], Message::Pick)
///     .with_rows(records.iter().map(|r| [r.name.clone(), r.role.clone()]))
///     .on_activate(Message::Open);
/// ```
///
/// # This widget scrolls itself, and that is the whole design
///
/// [`List`](super::List) deliberately owns no scrolling: it cooperates with a
/// [`set_scrollable`](crate::Ui::set_scrollable) viewport. A table cannot,
/// for one structural reason — the **header**. A header inside the viewport
/// scrolls away with the rows; a header outside it is a second widget whose
/// column layout has to be kept in agreement with the first, which is exactly
/// the drift a table widget exists to prevent.
///
/// So the table windows its *data* instead: it owns the index of the first
/// visible row, draws the header pinned and then only the rows that fit, and
/// scrolling changes which records are drawn rather than moving anything.
/// The wheel scrolls it, PageUp and PageDown page it, and a selection moved
/// by keyboard drags the window along with it.
///
/// This is also what makes row count a non-question: **paint cost follows the
/// rectangle, not the data.** Ten thousand rows cost what nine cost, because
/// the rows outside the window are never even iterated.
///
/// # One column definition places everything
///
/// The header title and every cell in a column come from the same [`Column`],
/// so they cannot drift apart — the alignment bug a hand-built grid gets
/// wrong the first time somebody edits one of its two copies.
///
/// # Selection and activation are [`List`](super::List)'s contract
///
/// An [`Option`] selection, separate select and activate messages, `Enter` or
/// a double-click to activate, [`activate_on_click`](Table::activate_on_click)
/// for touch, no wrap at the ends, and **one node, so one tab stop**. The
/// double-click window reads [`Ui::tick`](crate::Ui::tick)'s clock, and the
/// pairing rules are literally shared code.
///
/// # What this deliberately is not
///
/// Cells are text. A grid of live widgets — editors in cells, buttons in
/// cells — is a different thing, and `examples/table-editor` shows the
/// pattern this toolkit prefers: select a row, edit it in a form beside the
/// table.
///
/// Sorting belongs to the application, which owns the data. The table does the
/// two halves only it can: [`on_header`](Table::on_header) reports which title
/// was pressed, and [`set_sorted`](Table::set_sorted) marks the column the
/// application sorted by. A header is a pointer's way in, so an application
/// that sorts wants a key for it as well.
#[derive(Clone, Debug)]
pub struct Table<M> {
    columns: Vec<Column>,
    rows: Vec<Vec<String>>,
    selected: Option<usize>,
    /// Whether more than one row can be marked.
    multi: bool,
    /// The marked rows, all of them real; empty unless `multi`.
    marks: BTreeSet<usize>,
    /// Where a range held open with Shift starts.
    anchor: Option<usize>,
    hovered: Option<usize>,
    /// Index of the first row inside the window.
    scroll: usize,
    row_height: Option<i32>,
    selection: Option<fn(usize) -> M>,
    activation: Option<fn(usize) -> M>,
    header: Option<fn(usize) -> M>,
    sorted: Option<(usize, SortOrder)>,
    single_click: bool,
    clicks: ClickPair,
    role: Role,
    /// What the rows lie flat on, when they do.
    soft: Option<Role>,
    /// A drawing for each row, and its colour; empty when there are none.
    icons: Vec<(&'static Icon, Role)>,
    /// The size of a tile, when the rows are drawn as tiles.
    tiles: Option<Size>,
    style: TextStyle,
}

impl<M> Table<M> {
    /// A table with no rows yet, reporting selection through `message`.
    pub fn new(
        columns: impl IntoIterator<Item = impl Into<Column>>,
        message: fn(usize) -> M,
    ) -> Self {
        Self {
            columns: columns.into_iter().map(Into::into).collect(),
            rows: Vec::new(),
            selected: None,
            multi: false,
            marks: BTreeSet::new(),
            anchor: None,
            hovered: None,
            scroll: 0,
            row_height: None,
            selection: Some(message),
            activation: None,
            header: None,
            sorted: None,
            single_click: false,
            clicks: ClickPair::default(),
            role: Role::Primary,
            soft: None,
            icons: Vec::new(),
            tiles: None,
            style: TextStyle::built_in(16),
        }
    }

    /// A table that emits nothing — for a selection the application reads
    /// rather than reacts to, exactly as [`List::inert`](super::List::inert).
    /// Clicks and keys still move the selection; nothing is reported.
    pub fn inert(columns: impl IntoIterator<Item = impl Into<Column>>) -> Self {
        Self {
            columns: columns.into_iter().map(Into::into).collect(),
            rows: Vec::new(),
            selected: None,
            multi: false,
            marks: BTreeSet::new(),
            anchor: None,
            hovered: None,
            scroll: 0,
            row_height: None,
            selection: None,
            activation: None,
            header: None,
            sorted: None,
            single_click: false,
            clicks: ClickPair::default(),
            role: Role::Primary,
            soft: None,
            icons: Vec::new(),
            tiles: None,
            style: TextStyle::built_in(16),
        }
    }

    /// Sets the rows, builder-style.
    pub fn with_rows(
        mut self,
        rows: impl IntoIterator<Item = impl IntoIterator<Item = impl Into<String>>>,
    ) -> Self {
        self.set_rows(rows);
        self
    }

    /// Sets the message sent when a row is activated by `Enter` or a
    /// double-click.
    pub fn on_activate(mut self, message: fn(usize) -> M) -> Self {
        self.activation = Some(message);
        self
    }

    /// Sets the message sent with a column's index when its title is pressed.
    ///
    /// Without one, a press on the header does nothing.
    pub fn on_header(mut self, message: fn(usize) -> M) -> Self {
        self.header = Some(message);
        self
    }

    /// Makes a single click or tap activate as well as select — the touch
    /// answer, as on [`List`](super::List).
    pub fn activate_on_click(mut self) -> Self {
        self.single_click = true;
        self
    }

    /// Lets several rows be marked at once, the way a file browser does.
    ///
    /// [`selected`](Table::selected) is then the *current* row, where the
    /// keyboard is and the focus ring is drawn, and [`marked`](Table::marked)
    /// are the rows an action applies to. The two usually move together:
    ///
    /// - a click, or a key that moves, marks that row alone;
    /// - with Shift, everything from the last row marked without it;
    /// - Ctrl-click, or Ctrl+Space, marks or unmarks one row and leaves the
    ///   rest, and Ctrl with a key that moves only moves. ⌘ does as Ctrl;
    /// - Ctrl+A marks every row;
    /// - a secondary click on a marked row leaves the marks, so that a menu
    ///   opened there is about all of them.
    ///
    /// The select message is sent whenever either changes, with the current
    /// row, and the application reads the marks. Touch marks one row.
    pub fn multi_select(mut self) -> Self {
        self.multi = true;
        self
    }

    /// Sets the initially selected row. Out of range selects nothing.
    pub fn with_selected(mut self, index: Option<usize>) -> Self {
        self.set_selected(index);
        self
    }

    /// Draws the rows flat on `surface`, the selected ones with a tint of the
    /// role and not all of it, and the header as part of the surface: for a
    /// table that is most of a window.
    pub fn soft(mut self, surface: Role) -> Self {
        self.soft = Some(surface);
        self
    }

    /// Sets the height of every row, overriding the theme's field height.
    pub fn with_row_height(mut self, height: i32) -> Self {
        self.row_height = Some(height.max(1));
        self
    }

    /// Sets the colour role of the selected row.
    pub fn with_role(mut self, role: Role) -> Self {
        self.role = role;
        self
    }

    /// Sets the cells' font and size.
    pub fn with_style(mut self, style: TextStyle) -> Self {
        self.style = style;
        self
    }

    /// The selected row, if any.
    #[inline]
    pub const fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Selects a row **without emitting anything**. Out of range selects
    /// nothing — same honesty as [`List`](super::List).
    ///
    /// The window does not move: this is the application writing state, and
    /// yanking the view to wherever the write landed is a decision the
    /// application should make itself, with [`set_scroll`](Table::set_scroll).
    ///
    /// With [`multi_select`](Table::multi_select), the row is marked alone.
    pub fn set_selected(&mut self, index: Option<usize>) {
        self.selected = index.filter(|index| *index < self.rows.len());
        self.anchor = self.selected;
        self.marks.clear();
        if self.multi {
            self.marks.extend(self.selected);
        }
    }

    /// The marked rows, in order. Always empty without
    /// [`multi_select`](Table::multi_select).
    pub fn marked(&self) -> impl ExactSizeIterator<Item = usize> + '_ {
        self.marks.iter().copied()
    }

    /// Marks these rows and no others **without emitting anything**, leaving
    /// the current row where it is. Rows that do not exist are left out, and
    /// without [`multi_select`](Table::multi_select) all of them are.
    pub fn set_marked(&mut self, rows: impl IntoIterator<Item = usize>) {
        let count = if self.multi { self.rows.len() } else { 0 };
        self.marks = rows.into_iter().filter(|row| *row < count).collect();
    }

    /// The column marked as sorted, and which way.
    #[inline]
    pub const fn sorted(&self) -> Option<(usize, SortOrder)> {
        self.sorted
    }

    /// Marks a column's title with the way its rows run, or unmarks them all.
    ///
    /// Only the marker: the rows stay in the order the application gave them.
    pub fn set_sorted(&mut self, sorted: Option<(usize, SortOrder)>) {
        self.sorted = sorted;
    }

    /// The index of the first row inside the window.
    #[inline]
    pub const fn scroll(&self) -> usize {
        self.scroll
    }

    /// Scrolls so `index` is the first visible row, as far as the data allows.
    ///
    /// Clamping happens against the row count here and against the rectangle
    /// at paint time, so a scroll set before the widget knows its bounds still
    /// comes out right.
    pub fn set_scroll(&mut self, index: usize) {
        self.scroll = index.min(self.rows.len().saturating_sub(1));
    }

    /// How many rows there are.
    #[inline]
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// The columns, in order.
    #[inline]
    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    /// One cell's text; empty for a row or column that is not there — a row
    /// shorter than the column list simply has empty cells at the end.
    pub fn cell(&self, row: usize, column: usize) -> &str {
        self.rows
            .get(row)
            .and_then(|cells| cells.get(column))
            .map_or("", String::as_str)
    }

    /// Replaces every row, dropping a selection that no longer exists, and any
    /// marks but the selected row's, and clamping the window back into range.
    pub fn set_rows(
        &mut self,
        rows: impl IntoIterator<Item = impl IntoIterator<Item = impl Into<String>>>,
    ) {
        self.rows = rows
            .into_iter()
            .map(|cells| cells.into_iter().map(Into::into).collect())
            .collect();
        self.set_selected(self.selected);
        self.scroll = self.scroll.min(self.rows.len().saturating_sub(1));
        self.icons.clear();
        // A remembered click points at a row that may now be something else.
        self.clicks.forget();
    }

    /// Gives each row a drawing, before the text of its first column, in the
    /// colour of a role where that can be told from the row.
    ///
    /// In the order of the rows, and gone with them: set these after
    /// [`set_rows`](Table::set_rows). A row past the last of them has none, and
    /// its text still lines up with the others'.
    pub fn set_icons(&mut self, icons: impl IntoIterator<Item = (&'static Icon, Role)>) {
        self.icons = icons.into_iter().collect();
    }

    /// Draws the rows as tiles of this size, side by side, or as rows again.
    ///
    /// A tile is its row's icon with the text of its first column under it, on
    /// two lines if it needs them. Everything else is as it was: the same
    /// selection, marks and messages, and the header, which still sorts. The
    /// arrow keys go in all four directions, the scroll moves by whole lines,
    /// and a line holds as many tiles as fit.
    pub fn set_tiles(&mut self, tiles: Option<Size>) {
        self.tiles = tiles;
    }

    /// Appends one row, reporting its index.
    pub fn push_row(&mut self, cells: impl IntoIterator<Item = impl Into<String>>) -> usize {
        self.rows.push(cells.into_iter().map(Into::into).collect());
        self.rows.len() - 1
    }

    /// Rewrites one cell, reporting whether the text actually changed.
    ///
    /// For the panel that writes its readings every cycle: an unchanged cell
    /// must not cost a repaint, and [`widget_mut`](crate::Ui::widget_mut)
    /// cannot know that on its own. Out of range changes nothing.
    pub fn update_cell(&mut self, row: usize, column: usize, text: &str) -> bool {
        let Some(cell) = self
            .rows
            .get_mut(row)
            .and_then(|cells| cells.get_mut(column))
        else {
            return false;
        };
        if cell == text {
            return false;
        }
        *cell = text.to_string();
        true
    }

    /// Replaces the colour role.
    pub fn set_role(&mut self, role: Role) {
        self.role = role;
    }

    /// Replaces the cells' font and size.
    pub fn set_style(&mut self, style: TextStyle) {
        self.style = style;
    }

    /// Height every row — and the header — is drawn at.
    pub fn row_height(&self, theme: &Theme) -> i32 {
        self.row_height.unwrap_or(theme.metrics.size_field).max(1)
    }

    /// How many data rows a rectangle of `height` shows under its header.
    pub fn visible_rows(&self, theme: &Theme, height: i32) -> usize {
        let row = self.row_height(theme);
        ((height - row).max(0) / row) as usize
    }

    /// Height this table needs to show `rows` rows and its header.
    ///
    /// Offered, never called by the tree — the application does its own
    /// arithmetic and passes a rectangle.
    pub fn preferred_height(&self, theme: &Theme, rows: usize) -> i32 {
        let row = i64::from(self.row_height(theme));
        (row * (rows.min(i32::MAX as usize) as i64 + 1)).min(i64::from(i32::MAX)) as i32
    }

    /// How the rows are laid out under the header of a table this size.
    fn grid(&self, theme: &Theme, bounds: Rect) -> Grid {
        let row = self.row_height(theme);
        match self.tiles {
            None => Grid {
                across: 1,
                down: self.visible_rows(theme, bounds.height),
                width: bounds.width,
                height: row,
            },
            Some(tile) => {
                let clamp = |side: u32| i32::try_from(side).unwrap_or(i32::MAX).max(1);
                let (width, height) = (clamp(tile.width), clamp(tile.height));
                let across = (bounds.width / width).max(1);
                Grid {
                    across: across as usize,
                    down: ((bounds.height - row).max(0) / height) as usize,
                    // What is left over is shared, so that both edges are used.
                    width: (bounds.width / across).max(1),
                    height,
                }
            }
        }
    }

    /// The furthest the window can scroll.
    fn max_scroll(&self, grid: Grid) -> usize {
        let lines = self.rows.len().div_ceil(grid.across);
        lines.saturating_sub(grid.down.max(1)) * grid.across
    }

    /// The first row drawn: where the window is, as far as the data allows and
    /// at the start of a line.
    fn first(&self, grid: Grid) -> usize {
        let scroll = self.scroll.min(self.max_scroll(grid));
        scroll - scroll % grid.across
    }

    /// Moves the window so `index` is inside it — `table-editor`'s rule.
    fn ensure_visible(&mut self, index: usize, grid: Grid) {
        let (line, first) = (index / grid.across, self.scroll / grid.across);
        let down = grid.down.max(1);
        if line < first {
            self.scroll = line * grid.across;
        } else if line >= first + down {
            self.scroll = (line + 1 - down) * grid.across;
        }
    }

    /// Scrolls just as far as it takes to show `row` in a table with these
    /// `bounds`, and not at all if it is on screen already.
    ///
    /// For an application that has moved the selection itself; see
    /// [`set_selected`](Table::set_selected).
    pub fn reveal(&mut self, row: usize, theme: &Theme, bounds: Rect) {
        if row < self.rows.len() {
            let grid = self.grid(theme, bounds);
            self.scroll = self.first(grid);
            self.ensure_visible(row, grid);
        }
    }

    /// Which row is under `point` in a table with these `bounds`, if any.
    /// Points in the header, in the empty space after the last row, or outside
    /// the bounds belong to no row.
    pub fn row_at(&self, theme: &Theme, bounds: Rect, point: Point) -> Option<usize> {
        let top = bounds.y + self.row_height(theme);
        if self.rows.is_empty() || !bounds.contains(point) || point.y < top {
            return None;
        }
        let grid = self.grid(theme, bounds);
        let line = ((point.y - top) / grid.height) as usize;
        let across = ((point.x - bounds.x) / grid.width) as usize;
        if across >= grid.across {
            return None;
        }
        let index = self.first(grid).checked_add(line * grid.across + across)?;
        (index < self.rows.len()).then_some(index)
    }

    /// Which column's title is under `point`, if any. The gap between two
    /// titles belongs to the one before it, so the strip has no dead spots.
    fn header_at(&self, bounds: Rect, row_height: i32, point: Point) -> Option<usize> {
        if !bounds.contains(point) || point.y - bounds.y >= row_height {
            return None;
        }
        let spans = column_spans(bounds.width, &self.columns, padding(self.style.size_px));
        let x = point.x - bounds.x;
        // A column squeezed to nothing has no title to press.
        let hit = spans.iter().rposition(|&(at, w)| w > 0 && at <= x);
        hit.or_else(|| spans.iter().position(|&(_, w)| w > 0))
    }

    /// Moves the selection, dragging the window along, and reports it.
    fn select(
        &mut self,
        target: Option<usize>,
        how: Mark,
        grid: Grid,
        ctx: &mut EventCtx<'_, M>,
    ) -> Handled {
        let Some(target) = target else {
            // At the end already; the key was still ours — see `List::select`.
            return Handled::Yes;
        };
        self.ensure_visible(target, grid);
        let moved = self.selected != Some(target);
        let marked = self.multi && self.mark(target, how);
        self.selected = Some(target);
        if (moved || marked)
            && let Some(message) = self.selection
        {
            ctx.emit(message(target));
        }
        Handled::Yes
    }

    /// Changes the marks for a visit to `row`, reporting whether any changed.
    fn mark(&mut self, row: usize, how: Mark) -> bool {
        let marks = match how {
            Mark::Leave => return false,
            Mark::Toggle => {
                if !self.marks.remove(&row) {
                    self.marks.insert(row);
                }
                self.anchor = Some(row);
                return true;
            }
            Mark::Only => {
                self.anchor = Some(row);
                BTreeSet::from([row])
            }
            Mark::Through => {
                // Rows may have gone since the anchor was set.
                let last = self.rows.len().saturating_sub(1);
                let from = self.anchor.or(self.selected).unwrap_or(row).min(last);
                self.anchor = Some(from);
                (from.min(row)..=from.max(row)).collect()
            }
        };
        let changed = marks != self.marks;
        self.marks = marks;
        changed
    }

    /// Reports an activation, if anybody asked for one.
    fn activate(&mut self, row: usize, ctx: &mut EventCtx<'_, M>) -> Handled {
        if let Some(message) = self.activation {
            ctx.emit(message(row));
        }
        Handled::Yes
    }

    /// `by` rows in the direction of travel, or `None` at the end. No wrap,
    /// for [`List`](super::List)'s reason. From nothing, lands on the near end.
    fn step(&self, forward: bool, by: usize) -> Option<usize> {
        let last = self.rows.len().checked_sub(1)?;
        match self.selected {
            None => Some(if forward { 0 } else { last }),
            Some(index) if forward && index + by <= last => Some(index + by),
            // Down from above a short last line still gets to it.
            Some(index) if forward && index / by < last / by => Some(last),
            Some(_) if forward => None,
            Some(index) => index.checked_sub(by),
        }
    }

    /// Fill and text colour for one row, in whichever look this table has.
    fn colors(&self, ctx: &PaintCtx<'_>, kind: RowKind) -> (Color, Color) {
        match self.soft {
            Some(surface) => soft_row_colors(ctx.theme, ctx.state, self.role, kind, true, surface),
            None => row_colors(ctx.theme, ctx.state, self.role, kind, true),
        }
    }

    /// The cells of one row, at the places its header's titles have.
    fn paint_cells(
        &self,
        ctx: &mut PaintCtx<'_>,
        canvas: &mut Pen<'_>,
        index: usize,
        row: Rect,
        spans: &[(i32, i32)],
        (fill, content): (Color, Color),
    ) {
        for (c, (column, &(x, w))) in self.columns.iter().zip(spans).enumerate() {
            let mut cell = Rect::new(row.x + x, row.y, w, row.height);
            if c == 0 && !self.icons.is_empty() {
                let side = (i32::from(self.style.size_px) * 5 / 4).min(row.height);
                if let Some(&(icon, role)) = self.icons.get(index) {
                    let at = Rect::new(cell.x, row.y + (row.height - side) / 2, side, side);
                    let color = tint(ctx.theme, role, fill, content);
                    canvas.with_clip(cell).draw_icon(icon, at, color, fill);
                }
                let taken = (side + padding(self.style.size_px)).min(cell.width);
                cell.x += taken;
                cell.width -= taken;
            }
            let text = self.cell(index, c);
            if cell.is_empty() || text.is_empty() {
                continue;
            }
            let text = elided(ctx.text, self.style, text, cell.width);
            let color = if column.muted {
                muted(fill, content)
            } else {
                content
            };
            draw_aligned(
                &mut canvas.with_clip(cell),
                ctx.text,
                self.style,
                cell,
                (column.align, Align::Center),
                &text,
                color,
            );
        }
    }

    /// One row as a tile: its icon, and the text of its first column under it.
    fn paint_tile(
        &self,
        ctx: &mut PaintCtx<'_>,
        canvas: &mut Pen<'_>,
        index: usize,
        tile: Rect,
        (fill, content): (Color, Color),
    ) {
        let pad = padding(self.style.size_px) / 2;
        let line = ctx.text.measure(self.style, "Mg").height as i32;
        let inner = Rect::new(tile.x + pad, tile.y, (tile.width - pad * 2).max(0), line);
        let text_height = line * 2 + pad;
        let side = (tile.height - text_height - pad * 2)
            .min(inner.width)
            .max(0);
        if let Some(&(icon, role)) = self.icons.get(index) {
            let x = tile.x + (tile.width - side) / 2;
            let at = Rect::new(x, tile.y + pad, side, side);
            canvas.draw_icon(icon, at, tint(ctx.theme, role, fill, content), fill);
        }
        let text = self.cell(index, 0);
        let end = fitting(ctx.text, self.style, text, inner.width);
        // Between two words if there is such a place in the later half of it.
        let end = if end < text.len() {
            let gap = |c: char| matches!(c, ' ' | '-' | '_' | '.');
            let word = text[..end].rfind(gap).map(|at| at + 1);
            word.filter(|&at| at * 2 > end).unwrap_or(end)
        } else {
            end
        };
        let (first, rest) = text.split_at(end);
        let rest = elided(ctx.text, self.style, rest.trim_start(), inner.width);
        for (n, text) in [first, &rest].into_iter().enumerate() {
            let at = Rect {
                y: tile.bottom() - text_height + line * n as i32,
                ..inner
            };
            draw_aligned(
                &mut canvas.with_clip(at),
                ctx.text,
                self.style,
                at,
                (Align::Center, Align::Center),
                text,
                content,
            );
        }
    }
}

/// Where the rows go under the header: side by side as tiles, or one a line.
#[derive(Clone, Copy, Debug)]
struct Grid {
    /// Rows on a line.
    across: usize,
    /// Whole lines on screen.
    down: usize,
    /// The size of each row's rectangle.
    width: i32,
    height: i32,
}

/// What visiting a row does to the marks of a table that has them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    /// This row and no other.
    Only,
    /// Everything from the anchor to this row.
    Through,
    /// This row the other way round, the rest as they were.
    Toggle,
    /// Nothing.
    Leave,
}

/// Whether the key that adds to a selection is held: Ctrl, or ⌘ on a Mac.
const fn adding(held: Modifiers) -> bool {
    held.contains(Modifiers::CTRL) || held.contains(Modifiers::SUPER)
}

/// Space between a cell's content and its column's edge.
#[inline]
const fn padding(size_px: u16) -> i32 {
    let half = size_px as i32 / 2;
    if half < 4 { 4 } else { half }
}

/// A small triangle in the middle of `slot`, as wide as it, drawn because the
/// built-in font has no glyph for one.
fn sort_marker(canvas: &mut Pen<'_>, slot: Rect, order: SortOrder, color: Color) {
    let height = slot.width / 2;
    let top = slot.y + (slot.height - height) / 2;
    let (base, tip) = match order {
        SortOrder::Ascending => (top + height, top),
        SortOrder::Descending => (top, top + height),
    };
    // 8.8 fixed point, which is what the rasteriser takes.
    let points = [
        (slot.x * 256, base * 256),
        (slot.right() * 256, base * 256),
        (slot.x * 256 + slot.width * 128, tip * 256),
    ];
    canvas.fill_polygon_fx(&points, color);
}

/// Where each column sits inside a row of `width`: `(x offset, width)` pairs.
///
/// Fixed columns take what they asked for; flex columns share what is left,
/// with the leftmost flex columns absorbing the remainder pixel by pixel so
/// the row is filled exactly. When the fixed columns alone overflow the row,
/// the later ones are squeezed to nothing rather than drawn outside — each
/// cell is clipped to its own box, so the failure is text cut short.
fn column_spans(width: i32, columns: &[Column], pad: i32) -> Vec<(i32, i32)> {
    let gaps = pad * (columns.len().max(1) as i32 - 1) + pad * 2;
    let fixed: i64 = columns.iter().filter_map(|c| c.width.map(i64::from)).sum();
    let flexes = columns.iter().filter(|c| c.width.is_none()).count() as i64;
    let leftover = (i64::from(width) - i64::from(gaps) - fixed).max(0);
    let (share, mut spare) = if flexes > 0 {
        ((leftover / flexes) as i32, (leftover % flexes) as i32)
    } else {
        (0, 0)
    };

    let mut spans = Vec::with_capacity(columns.len());
    let mut x = pad;
    for column in columns {
        let w = match column.width {
            Some(fixed) => fixed,
            None => {
                let extra = i32::from(spare > 0);
                spare -= extra;
                share + extra
            }
        };
        // Never past the right edge: the last columns squeeze to zero instead.
        let w = w.min((width - pad - x).max(0));
        spans.push((x, w));
        x += w + pad;
    }
    spans
}

impl<M: 'static> Widget<M> for Table<M> {
    fn describe(&self) -> Option<&dyn DynDescribe> {
        Some(self)
    }

    fn describe_mut(&mut self) -> Option<&mut dyn DynDescribe> {
        Some(self)
    }
    fn measure(&self, ctx: &mut MeasureCtx<'_>, _offered: Offer) -> Measured {
        // The header plus the rows it holds. No width: the columns divide
        // whatever they are given, which is what `flex` on a column means.
        Measured::tall(self.preferred_height(ctx.theme, self.rows.len()))
    }

    fn paint(&self, ctx: &mut PaintCtx<'_>, canvas: &mut Pen<'_>) {
        let bounds = ctx.bounds;
        if bounds.is_empty() || self.columns.is_empty() {
            return;
        }
        let row_height = self.row_height(ctx.theme);
        let pad = padding(self.style.size_px);
        let spans = column_spans(bounds.width, &self.columns, pad);
        let radius = ctx.theme.radius(Radius::Field);

        // The backdrop, exactly as `List` paints its own: a widget drawing
        // text onto whatever happened to be behind it can promise nothing.
        let (backdrop, content) = self.colors(ctx, RowKind::Resting);
        canvas.fill_rect(bounds, backdrop);

        // The header: pinned, on its own recessed strip, titles placed by the
        // same spans as the cells below them.
        let header = Rect::new(bounds.x, bounds.y, bounds.width, row_height);
        let (strip, title_color) = if self.soft.is_some() {
            (backdrop, muted(backdrop, content))
        } else {
            interactive_pair(ctx.theme, Role::Base200, ctx.state)
        };
        canvas.fill_rect(header, strip);
        for (c, (column, &(x, w))) in self.columns.iter().zip(&spans).enumerate() {
            let mut cell = Rect::new(bounds.x + x, header.y, w, header.height);
            if let Some((sorted, order)) = self.sorted
                && sorted == c
                && !cell.is_empty()
            {
                // Beside the title, on the side away from the edge it lines up
                // on, so that it can belong to no other column. A title too
                // long for both is cut short rather than the marker.
                let mark = i32::from(self.style.size_px / 2).max(6);
                let taken = (mark + pad / 2).min(cell.width);
                let text = ctx.text.measure_line(self.style, &column.title);
                cell.width -= taken;
                let text = text.min(cell.width);
                let at = if column.align == Align::End {
                    cell.x += taken;
                    cell.right() - text - taken
                } else {
                    cell.x + column.align.offset(cell.width, text) + text + taken - mark
                };
                let slot = Rect::new(at, cell.y, mark, cell.height);
                sort_marker(&mut canvas.with_clip(header), slot, order, title_color);
            }
            if cell.is_empty() || column.title.is_empty() {
                continue;
            }
            let mut clipped = canvas.with_clip(cell);
            draw_aligned(
                &mut clipped,
                ctx.text,
                self.style,
                cell,
                (column.align, Align::Center),
                &column.title,
                title_color,
            );
        }

        // The rows that fit, and only those: rows outside the window are not
        // iterated, which is the whole virtualisation story.
        let grid = self.grid(ctx.theme, bounds);
        let fits = grid.down * grid.across;
        let scroll = self.first(grid);
        let hovered = hovered_row(ctx.state, self.hovered);
        for index in (scroll..self.rows.len()).take(fits) {
            let slot = index - scroll;
            let row = Rect::new(
                bounds.x + grid.width * (slot % grid.across) as i32,
                bounds.y + row_height + grid.height * (slot / grid.across) as i32,
                grid.width,
                grid.height,
            );
            // Tiles side by side are told apart when both are marked.
            let row = if self.tiles.is_some() {
                let (width, height) = ((row.width - 4).max(0), (row.height - 4).max(0));
                Rect::new(row.x + 2, row.y + 2, width, height)
            } else {
                row
            };
            let current = self.selected == Some(index);
            let marked = if self.multi {
                self.marks.contains(&index)
            } else {
                current
            };
            let kind = if marked {
                RowKind::Selected
            } else if hovered == Some(index) {
                RowKind::Hovered
            } else {
                RowKind::Resting
            };
            let colors = self.colors(ctx, kind);
            if kind != RowKind::Resting {
                canvas.fill_rounded_rect(row, radius, colors.0);
            }
            if current && ctx.state.contains(VisualState::FOCUSED) {
                focus_ring(ctx.theme, row, radius, canvas);
            }
            if self.tiles.is_some() {
                self.paint_tile(ctx, canvas, index, row, colors);
            } else {
                self.paint_cells(ctx, canvas, index, row, &spans, colors);
            }
        }

        // The thumb: where the window sits in the data, when there is more of
        // it than the window shows. Rounded division so a window at the end
        // reads as at the end.
        if self.rows.len() > fits && fits > 0 {
            let region = Rect::new(
                bounds.right() - THUMB,
                bounds.y + row_height,
                THUMB,
                bounds.height - row_height,
            );
            let len = self.rows.len() as i64;
            let h = (i64::from(region.height) * fits as i64 / len).max(8) as i32;
            let travel = i64::from(region.height - h);
            let top = if self.max_scroll(grid) > 0 {
                (travel * scroll as i64 / self.max_scroll(grid) as i64) as i32
            } else {
                0
            };
            let (thumb, _) = interactive_pair(ctx.theme, Role::Base300, ctx.state);
            canvas.fill_rounded_rect(
                Rect::new(region.x, region.y + top, THUMB, h),
                THUMB / 2,
                thumb,
            );
        }

        if ctx.state.contains(VisualState::FOCUSED) && self.selected.is_none() {
            focus_ring(ctx.theme, bounds, radius, canvas);
        }
    }

    fn on_event(&mut self, event: &Event<'_>, ctx: &mut EventCtx<'_, M>) -> Handled {
        let row_height = self.row_height(ctx.theme);
        let grid = self.grid(ctx.theme, ctx.bounds);

        match event {
            Event::Input(InputEvent::PointerMoved { position }) => {
                let row = self.row_at(ctx.theme, ctx.bounds, *position);
                if row == self.hovered {
                    return Handled::No;
                }
                self.hovered = row;
                Handled::Yes
            }
            Event::Input(InputEvent::PointerScroll { delta_y, .. }) => {
                if self.max_scroll(grid) == 0 {
                    // Nothing to scroll: declined, so a viewport this table
                    // sits inside can have the wheel instead.
                    return Handled::No;
                }
                // Positive delta scrolls down the content — the convention the
                // tree's own viewports follow. A delta smaller than a row
                // still moves one, so a gentle wheel is never ignored.
                let lines = ((delta_y.abs() as i32) / grid.height).max(1) as usize;
                let magnitude = lines * grid.across;
                let scroll = if *delta_y > 0.0 {
                    self.first(grid).saturating_add(magnitude)
                } else {
                    self.first(grid).saturating_sub(magnitude)
                };
                let scroll = scroll.min(self.max_scroll(grid));
                if scroll == self.scroll {
                    return Handled::Yes;
                }
                self.scroll = scroll;
                Handled::Yes
            }
            Event::Input(
                input @ (InputEvent::PointerButton {
                    state: ElementState::Up,
                    position,
                    ..
                }
                | InputEvent::TouchUp {
                    position,
                    cancelled: false,
                    ..
                }),
            ) => {
                let Some(row) = self.row_at(ctx.theme, ctx.bounds, *position) else {
                    if let Some(message) = self.header
                        && let Some(column) = self.header_at(ctx.bounds, row_height, *position)
                    {
                        ctx.emit(message(column));
                        return Handled::Yes;
                    }
                    return Handled::No;
                };
                let how = match input {
                    InputEvent::PointerButton { button, .. }
                        if *button != PointerButton::Left && self.marks.contains(&row) =>
                    {
                        Mark::Leave
                    }
                    InputEvent::PointerButton { modifiers, .. } if adding(*modifiers) => {
                        Mark::Toggle
                    }
                    InputEvent::PointerButton { modifiers, .. }
                        if modifiers.contains(Modifiers::SHIFT) =>
                    {
                        Mark::Through
                    }
                    _ => Mark::Only,
                };
                if self.multi && how != Mark::Only {
                    // Marking is not half of a double-click.
                    self.clicks.forget();
                    return self.select(Some(row), how, grid, ctx);
                }
                let intent = self.clicks.classify(row, ctx.now_ms, self.single_click);
                // Selection first, always — the second click of a pair finds
                // the row selected and emits nothing, so a pair is one
                // selection and one activation.
                let handled = self.select(Some(row), Mark::Only, grid, ctx);
                if intent == Intent::Activate {
                    self.activate(row, ctx);
                }
                handled
            }
            Event::Input(InputEvent::Key {
                code,
                state: ElementState::Down,
                modifiers,
                ..
            }) if ctx.state.contains(VisualState::FOCUSED) => {
                let last = self.rows.len().checked_sub(1);
                let page = grid.down.max(1) * grid.across;
                let how = if modifiers.contains(Modifiers::SHIFT) {
                    Mark::Through
                } else if adding(*modifiers) {
                    Mark::Leave
                } else {
                    Mark::Only
                };
                let target = match code {
                    KeyCode::ArrowDown => self.step(true, grid.across),
                    KeyCode::ArrowUp => self.step(false, grid.across),
                    KeyCode::ArrowRight if self.tiles.is_some() => self.step(true, 1),
                    KeyCode::ArrowLeft if self.tiles.is_some() => self.step(false, 1),
                    KeyCode::Home => last.map(|_| 0),
                    KeyCode::End => last,
                    KeyCode::PageDown => {
                        last.map(|last| self.selected.map_or(0, |row| row + page).min(last))
                    }
                    KeyCode::PageUp => {
                        last.map(|_| self.selected.map_or(0, |row| row.saturating_sub(page)))
                    }
                    KeyCode::Enter | KeyCode::NumpadEnter => {
                        return match self.selected {
                            Some(row) => self.activate(row, ctx),
                            None => Handled::No,
                        };
                    }
                    KeyCode::Space if self.multi && adding(*modifiers) => {
                        return self.select(self.selected, Mark::Toggle, grid, ctx);
                    }
                    KeyCode::A if self.multi && adding(*modifiers) => {
                        let current = self.selected.or(last.map(|_| 0));
                        self.set_marked(0..self.rows.len());
                        self.selected = current;
                        if let (Some(row), Some(message)) = (current, self.selection) {
                            ctx.emit(message(row));
                        }
                        return Handled::Yes;
                    }
                    _ => return Handled::No,
                };
                self.select(target, how, grid, ctx)
            }
            _ => Handled::No,
        }
    }

    fn accepts_pointer(&self) -> bool {
        true
    }

    /// A table with no rows is not a tab stop: focusing one strands the
    /// keyboard on a widget no key does anything to. An inert one still is,
    /// as with [`List`](super::List) — its selection moves, it just says
    /// nothing about it.
    fn focusable(&self) -> bool {
        !self.rows.is_empty()
    }
}

impl<M> Describe for Table<M> {
    const KIND: &'static str = "table";
    const DOC: &'static str = "Columns of cells under a header that stays put.";
    const GROUP: Group = Group::Data;
    const ICON: &'static denise::icon::Icon = &super::icons::TABLE;

    const PROPERTIES: &'static [Property] = &[
        Property::new(
            "column",
            PropertyKind::List,
            "The columns, as `column` child nodes. Real data: a table's columns are its shape, not its contents.",
        ),
        Property::new(
            "row",
            PropertyKind::Placeholder,
            "Rows to show on a canvas, as `row` child nodes inside `design`. The application supplies the real records, so these never reach a kiosk.",
        ),
        Property::new(
            "selected",
            PropertyKind::Int {
                min: 0,
                max: i32::MAX,
            },
            "The selected row. An index no row has selects nothing, rather than the nearest row.",
        ),
        Property::new(
            "on-select",
            PropertyKind::Message(Payload::Index),
            "Emitted with the row's index whenever the selection moves.",
        ),
        Property::new(
            "on-activate",
            PropertyKind::Message(Payload::Index),
            "Emitted on Enter, or a double press.",
        ),
        Property::new(
            "on-header",
            PropertyKind::Message(Payload::Index),
            "Emitted with the column's index when its title is pressed, for an application that sorts.",
        ),
        Property::new(
            "activate-on-click",
            PropertyKind::Bool,
            "A single press activates as well as selects.",
        ),
        Property::new(
            "multi-select",
            PropertyKind::Bool,
            "Several rows can be marked at once, with Shift and Ctrl.",
        ),
        Property::new(
            "row-height",
            PropertyKind::Int { min: 16, max: 200 },
            "Height of every row in logical pixels, overriding the theme's field height.",
        )
        .in_pixels(),
        Property::new(
            "role",
            PropertyKind::Enum(ROLES),
            "Colour role of the selected row.",
        ),
        Property::new(
            "size",
            PropertyKind::Int { min: 6, max: 96 },
            "Text size in logical pixels.",
        )
        .in_pixels(),
    ];

    fn get(&self, name: &str) -> Option<Value> {
        Some(match name {
            // Nothing selected and no row height of its own report nothing at
            // all, so a property left at its default need not be written out.
            "selected" => Value::Int(i32::try_from(self.selected?).unwrap_or(i32::MAX)),
            "activate-on-click" => Value::Bool(self.single_click),
            "multi-select" => Value::Bool(self.multi),
            "row-height" => Value::Int(self.row_height?),
            "role" => Value::role(self.role),
            "size" => Value::Int(i32::from(self.style.size_px)),
            _ => return None,
        })
    }

    fn apply(&mut self, name: &str, value: Value) -> Result<(), Mismatch> {
        match name {
            // Through the setter, which drops a row that is not there rather
            // than remembering an index nothing can draw.
            "selected" => self.set_selected(Some(value.as_index()?)),
            // Built from the child nodes; an inspector edits them
            // where they live. See `PropertyKind::List`, and
            // `PropertyKind::Placeholder` for `row`, which the application
            // replaces at run time.
            "on-select" | "on-activate" | "on-header" | "column" | "row" => {
                return Err(Mismatch::Supplied);
            }
            "activate-on-click" => self.single_click = value.as_bool()?,
            "multi-select" => {
                self.multi = value.as_bool()?;
                self.set_selected(self.selected);
            }
            "row-height" => self.row_height = Some(value.as_int()?.max(1)),
            "role" => self.role = value.as_role()?,
            "size" => self.style.size_px = value.as_size()?,
            _ => return Err(Mismatch::Unknown),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use denise::theme;

    fn columns() -> Vec<Column> {
        alloc::vec![
            Column::new("Navn", 190),
            Column::flex("Rolle"),
            Column::new("Alder", 60).align_end(),
        ]
    }

    fn rows(n: usize) -> Vec<[String; 3]> {
        (0..n)
            .map(|i| {
                [
                    alloc::format!("Person {i}"),
                    alloc::format!("Rolle {i}"),
                    alloc::format!("{}", 20 + i),
                ]
            })
            .collect()
    }

    fn table(n: usize) -> Table<usize> {
        Table::new(columns(), |index| index).with_rows(rows(n))
    }

    /// A table of plain rows with room for `down` of them.
    fn rows_of(down: usize) -> Grid {
        Grid {
            across: 1,
            down,
            width: 100,
            height: 20,
        }
    }

    // — the window —

    /// The window follows a keyboard selection in both directions, and only
    /// when it has to — `table-editor`'s rule, verbatim.
    #[test]
    fn the_window_follows_the_selection_only_when_it_leaves() {
        let mut t = table(100);
        t.ensure_visible(5, rows_of(10));
        assert_eq!(t.scroll(), 0, "a selection inside the window moves nothing");
        t.ensure_visible(10, rows_of(10));
        assert_eq!(t.scroll(), 1, "one past the bottom scrolls by one");
        t.ensure_visible(50, rows_of(10));
        assert_eq!(t.scroll(), 41, "a jump lands the target on the last slot");
        t.ensure_visible(3, rows_of(10));
        assert_eq!(t.scroll(), 3, "leaving upward puts the target on top");
    }

    /// The window never shows blank space below the last row when there are
    /// rows enough to fill it.
    #[test]
    fn the_scroll_clamps_to_the_last_full_window() {
        let t = table(25);
        assert_eq!(t.max_scroll(rows_of(10)), 15);
        assert_eq!(
            t.max_scroll(rows_of(30)),
            0,
            "a window bigger than the data"
        );
        assert_eq!(table(0).max_scroll(rows_of(10)), 0);

        let mut t = table(25);
        t.set_scroll(999);
        assert_eq!(t.scroll(), 24, "set_scroll clamps against the data");
    }

    /// Ten thousand rows and nine cost the same paint: only the window is
    /// iterated. This is the structural half of the claim — the loop runs
    /// `fits` times, so the row count cannot appear in the cost.
    #[test]
    fn a_huge_table_is_addressed_without_iterating_it() {
        let t = table(10_000);
        // Everything the paint path asks of the data is indexed, not scanned.
        assert_eq!(t.cell(9_999, 0), "Person 9999");
        assert_eq!(t.max_scroll(rows_of(9)), 9_991);
        assert_eq!(
            t.visible_rows(&theme::DARK, 400),
            (400 / t.row_height(&theme::DARK) - 1) as usize
        );
    }

    /// The header takes the first row's worth of height; what is left is rows.
    #[test]
    fn the_header_costs_one_row_of_height() {
        let t = table(5).with_row_height(30);
        assert_eq!(t.visible_rows(&theme::DARK, 300), 9);
        assert_eq!(
            t.visible_rows(&theme::DARK, 30),
            0,
            "room only for the header"
        );
        assert_eq!(t.visible_rows(&theme::DARK, 0), 0);
        assert_eq!(t.preferred_height(&theme::DARK, 5), 180);
    }

    // — hits —

    /// The header is nobody's row, the empty space below the last row is
    /// nobody's row, and a hit accounts for the window.
    #[test]
    fn hits_land_on_the_data_row_not_the_screen_row() {
        let mut t = table(50).with_row_height(20);
        t.set_scroll(30);
        let bounds = Rect::new(10, 10, 300, 100);
        assert_eq!(
            t.row_at(&theme::DARK, bounds, Point::new(50, 15)),
            None,
            "the header is not a row"
        );
        assert_eq!(
            t.row_at(&theme::DARK, bounds, Point::new(50, 35)),
            Some(30),
            "the first slot is the scrolled-to row"
        );
        assert_eq!(t.row_at(&theme::DARK, bounds, Point::new(50, 95)), Some(33));
        assert_eq!(
            t.row_at(&theme::DARK, bounds, Point::new(400, 35)),
            None,
            "outside"
        );

        let mut short = table(2).with_row_height(20);
        short.set_scroll(0);
        assert_eq!(
            short.row_at(&theme::DARK, bounds, Point::new(50, 75)),
            None,
            "below the last row is nobody's"
        );
    }

    /// Every pixel of the header belongs to a title, the rows below it do not,
    /// and a column with no room left has nothing to press.
    #[test]
    fn a_press_on_the_header_finds_its_column() {
        let t = table(5).with_row_height(20);
        let bounds = Rect::new(10, 10, 400, 100);
        let at = |x, y| t.header_at(bounds, 20, Point::new(x, y));
        assert_eq!(at(10, 15), Some(0), "the padding before the first title");
        assert_eq!(at(100, 15), Some(0));
        assert_eq!(at(250, 15), Some(1));
        assert_eq!(at(409, 15), Some(2), "the padding after the last title");
        assert_eq!(at(100, 35), None, "a row is not the header");
        assert_eq!(at(500, 15), None, "outside");

        let narrow = Rect::new(0, 0, 100, 100);
        assert_eq!(t.header_at(narrow, 20, Point::new(99, 5)), Some(0));
    }

    /// Pressed through the tree, a title sends its message and selects no row;
    /// a table nobody asked for one from sends nothing.
    #[test]
    fn a_pressed_title_is_reported_and_selects_nothing() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Said {
            Row(usize),
            Title(usize),
        }
        let press = |table: Table<Said>| {
            let mut ui = crate::Ui::new(denise::Size::new(400, 200), theme::DARK);
            let root = ui.root();
            let id = ui.add(root, table.with_rows(rows(5)), Rect::new(0, 0, 400, 200));
            let position = Point::new(395, 5);
            for state in [ElementState::Down, ElementState::Up] {
                ui.handle(&[InputEvent::PointerButton {
                    button: denise::PointerButton::Left,
                    state,
                    position,
                    modifiers: denise::Modifiers::NONE,
                }]);
            }
            let said: Vec<Said> = ui.drain_messages().collect();
            let selected = ui.widget::<Table<Said>>(id.unwrap()).unwrap().selected();
            (said, selected)
        };
        let plain = || Table::new(columns(), Said::Row);
        assert_eq!(
            press(plain().on_header(Said::Title)),
            (alloc::vec![Said::Title(2)], None)
        );
        assert_eq!(press(plain()), (Vec::new(), None));
    }

    // — marks —

    /// One hand through every way of marking, on the tree, the way it is used.
    #[test]
    fn marks_follow_the_modifiers_and_a_plain_table_has_none() {
        use denise::Modifiers as M;
        struct Hand(crate::Ui<usize>, crate::NodeId, u64);
        impl Hand {
            fn marks(&self) -> Vec<usize> {
                self.0
                    .widget::<Table<usize>>(self.1)
                    .unwrap()
                    .marked()
                    .collect()
            }
            fn click(&mut self, row: i32, button: PointerButton, modifiers: M) -> Vec<usize> {
                self.2 += 1000;
                self.0.tick(self.2);
                for state in [ElementState::Down, ElementState::Up] {
                    self.0.handle(&[InputEvent::PointerButton {
                        button,
                        state,
                        position: Point::new(50, 20 * (row + 1) + 5),
                        modifiers,
                    }]);
                }
                self.marks()
            }
            fn key(&mut self, code: KeyCode, modifiers: M) -> Vec<usize> {
                self.0.handle(&[InputEvent::Key {
                    code,
                    state: ElementState::Down,
                    repeat: false,
                    modifiers,
                }]);
                self.marks()
            }
        }
        let hand = |table: Table<usize>| {
            let mut ui = crate::Ui::new(denise::Size::new(400, 200), theme::DARK);
            let root = ui.root();
            let table = table.with_rows(rows(6)).with_row_height(20);
            let id = ui.add(root, table, Rect::new(0, 0, 400, 200)).unwrap();
            ui.focus(Some(id));
            Hand(ui, id, 0)
        };
        let (left, right) = (PointerButton::Left, PointerButton::Right);
        let mut h = hand(Table::new(columns(), |row| row).multi_select());

        assert_eq!(h.click(1, left, M::NONE), [1]);
        assert_eq!(h.click(3, left, M::SHIFT), [1, 2, 3]);
        assert_eq!(h.click(2, left, M::SHIFT), [1, 2], "the same anchor");
        assert_eq!(h.click(5, left, M::CTRL), [1, 2, 5]);
        assert_eq!(h.click(1, left, M::CTRL), [2, 5]);
        assert_eq!(h.click(5, right, M::NONE), [2, 5], "a menu about both");
        assert_eq!(h.click(4, right, M::NONE), [4], "a menu about another");

        assert_eq!(h.key(KeyCode::ArrowUp, M::SHIFT), [3, 4]);
        assert_eq!(h.key(KeyCode::Home, M::CTRL), [3, 4], "only moved");
        assert_eq!(h.key(KeyCode::Space, M::CTRL), [0, 3, 4]);
        assert_eq!(h.key(KeyCode::End, M::SHIFT), [0, 1, 2, 3, 4, 5]);
        assert_eq!(h.key(KeyCode::ArrowUp, M::NONE), [4]);
        h.0.drain_messages();
        assert_eq!(h.key(KeyCode::A, M::CTRL).len(), 6);
        assert_eq!(h.0.drain_messages().collect::<Vec<_>>(), [4]);

        // Fewer rows, and nothing marked that is not there.
        let table = h.0.widget_mut::<Table<usize>>(h.1).unwrap();
        table.set_marked([1, 99]);
        assert_eq!(table.marked().collect::<Vec<_>>(), [1]);
        table.set_rows(rows(2));
        assert_eq!(h.marks(), [], "the current row was the fifth");

        let mut plain = hand(Table::new(columns(), |row| row));
        plain.click(1, left, M::NONE);
        assert_eq!(plain.click(3, left, M::SHIFT), []);
        assert_eq!(plain.0.drain_messages().collect::<Vec<_>>(), [1, 3]);
    }

    // — tiles —

    /// Ten tiles, three a line with room for two lines: hits, keys and scroll
    /// all count in lines, and the last short line can be got to and shown.
    #[test]
    fn tiles_are_the_same_rows_side_by_side() {
        let mut t = table(10).with_row_height(20);
        t.set_tiles(Some(Size::new(100, 80)));
        let bounds = Rect::new(10, 10, 330, 190);
        let at = |t: &Table<usize>, x, y| t.row_at(&theme::DARK, bounds, Point::new(x, y));
        assert_eq!(at(&t, 15, 15), None, "the header");
        assert_eq!(at(&t, 15, 35), Some(0));
        assert_eq!(at(&t, 335, 35), Some(2), "the space left over is shared");
        assert_eq!(at(&t, 15, 115), Some(3));

        let grid = t.grid(&theme::DARK, bounds);
        assert_eq!((grid.across, grid.down, t.max_scroll(grid)), (3, 2, 6));
        t.set_scroll(99);
        assert_eq!(
            at(&t, 15, 115),
            Some(9),
            "the last line, and one tile in it"
        );
        assert_eq!(at(&t, 125, 115), None);
        t.reveal(4, &theme::DARK, bounds);
        assert_eq!(t.scroll(), 3);
        t.reveal(7, &theme::DARK, bounds);
        assert_eq!(t.scroll(), 3, "on screen already");

        t.set_selected(Some(4));
        assert_eq!((t.step(true, 3), t.step(false, 3)), (Some(7), Some(1)));
        t.set_selected(Some(8));
        assert_eq!(t.step(true, 3), Some(9), "nothing right below, but a line");
        t.set_selected(Some(9));
        assert_eq!(t.step(true, 3), None);
        t.set_selected(Some(1));
        assert_eq!(t.step(false, 3), None);
    }

    /// Icons and tiles paint at any size without going wrong, and an icon is
    /// drawn in its role's colour.
    #[test]
    fn icons_are_painted_in_rows_and_in_tiles() {
        for tiles in [None, Some(Size::new(90, 90)), Some(Size::new(0, 0))] {
            for (width, height) in [(1, 1), (60, 45), (300, 200)] {
                let size = Size::new(width, height);
                let mut ui = crate::Ui::new(size, theme::DARK);
                let root = ui.root();
                let mut t = table(9).soft(Role::Base100).with_row_height(20);
                t.set_icons([(&super::super::icons::TABLE, Role::Warning); 9]);
                t.set_tiles(tiles);
                ui.add(root, t, Rect::from_size(size)).unwrap();
                let mut pixels = alloc::vec![0; (width * height) as usize];
                let format = denise::PixelFormat::Xrgb8888;
                let age = denise::BufferAge::Undefined;
                let mut frame = denise::Frame::new(&mut pixels, size, width, format, age).unwrap();
                ui.paint(&mut frame);
                if width == 300 && tiles != Some(Size::new(0, 0)) {
                    let wanted = theme::DARK.color(Role::Warning);
                    let wanted = u32::from_be_bytes([0, wanted.r, wanted.g, wanted.b]);
                    assert!(pixels.iter().any(|p| p & 0xff_ffff == wanted), "{tiles:?}");
                }
            }
        }
    }

    // — columns —

    /// Fixed columns get what they asked for; flex columns share the rest and
    /// the row is filled exactly, remainder and all.
    #[test]
    fn flex_columns_share_the_leftover_exactly() {
        let cols = alloc::vec![Column::new("a", 100), Column::flex("b"), Column::flex("c"),];
        let spans = column_spans(400, &cols, 10);
        assert_eq!(spans[0], (10, 100));
        // Leftover: 400 - 4 gaps of 10 - 100 fixed = 260, shared 130/130.
        assert_eq!(spans[1].1 + spans[2].1, 260);
        assert!(
            (spans[1].1 - spans[2].1).abs() <= 1,
            "shares differ by more than the remainder"
        );
        // The row is filled exactly: last column ends one pad from the edge.
        assert_eq!(spans[2].0 + spans[2].1, 400 - 10);
    }

    /// Fixed widths that overflow the row squeeze the later columns to zero
    /// rather than drawing outside it.
    #[test]
    fn overflowing_columns_squeeze_rather_than_escape() {
        let cols = alloc::vec![
            Column::new("a", 300),
            Column::new("b", 300),
            Column::flex("c"),
        ];
        for width in [0, 50, 320, 640] {
            let spans = column_spans(width, &cols, 8);
            for (i, &(x, w)) in spans.iter().enumerate() {
                assert!(w >= 0, "width {width}: column {i} inverted");
                // A zero-width column draws nothing, so only a column with ink
                // can escape.
                assert!(
                    w == 0 || x + w <= width,
                    "width {width}: column {i} escaped ({x}+{w})"
                );
            }
        }
    }

    /// A bare string is a flex column, so the common case needs no builder.
    #[test]
    fn a_bare_string_is_a_flex_column() {
        let t: Table<usize> = Table::new(["Navn", "Rolle"], |i| i);
        assert_eq!(t.columns().len(), 2);
        assert_eq!(t.columns()[0].title(), "Navn");
        assert!(t.columns()[0].width.is_none());
    }

    // — the data —

    /// A short row reads as empty cells, not a panic — rows and columns come
    /// from different places and will disagree.
    #[test]
    fn a_short_row_has_empty_cells_at_the_end() {
        let mut t: Table<usize> = Table::new(columns(), |i| i);
        t.push_row(["bare", "to"]);
        assert_eq!(t.cell(0, 0), "bare");
        assert_eq!(t.cell(0, 2), "", "the missing cell is empty");
        assert_eq!(t.cell(5, 0), "", "a missing row is empty too");
    }

    /// Rewriting an unchanged cell reports nothing to repaint.
    #[test]
    fn writing_the_same_cell_reports_no_change() {
        let mut t = table(3);
        assert!(t.update_cell(1, 2, "99"));
        assert!(!t.update_cell(1, 2, "99"));
        assert_eq!(t.cell(1, 2), "99");
        assert!(!t.update_cell(50, 0, "x"), "out of range changes nothing");
    }

    /// Replacing the rows drops what no longer exists — selection, window and
    /// the remembered half of a click pair.
    #[test]
    fn replacing_the_rows_drops_what_no_longer_exists() {
        let mut t = table(50);
        t.set_selected(Some(40));
        t.set_scroll(35);
        t.set_rows(rows(5));
        assert_eq!(t.selected(), None, "the selection pointed past the end");
        assert_eq!(t.scroll(), 4, "the window clamped back into the data");

        let mut kept = table(50);
        kept.set_selected(Some(3));
        kept.set_rows(rows(10));
        assert_eq!(kept.selected(), Some(3), "a selection that exists survives");
    }

    /// Stepping does not wrap, and from nothing lands on the near end.
    #[test]
    fn stepping_stops_at_the_ends() {
        let mut t = table(3);
        assert_eq!(
            t.step(true, 1),
            Some(0),
            "first press lands on the near end"
        );
        t.set_selected(Some(2));
        assert_eq!(t.step(true, 1), None, "no wrap at the bottom");
        t.set_selected(Some(0));
        assert_eq!(t.step(false, 1), None, "no wrap at the top");
        assert_eq!(table(0).step(true, 1), None, "an empty table has no step");
    }

    /// An empty table is not a tab stop; an inert one with rows still is,
    /// following `List`: its selection moves, it just emits nothing.
    #[test]
    fn only_a_table_with_rows_is_a_tab_stop() {
        let empty_inert: Table<usize> = Table::inert(columns());
        assert!(!Widget::<usize>::focusable(&empty_inert));
        let empty: Table<usize> = Table::new(columns(), |i| i);
        assert!(!Widget::<usize>::focusable(&empty));
        assert!(Widget::<usize>::focusable(&table(3)));
    }
}
