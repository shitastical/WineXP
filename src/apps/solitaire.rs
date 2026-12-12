//! Solitaire (Klondike) — Windows XP "Solitaire".
//!
//! Source: Reborn XP's `js/apps/sol.js` (`https://xp.quenq.com/js/apps/sol.js`).
//! Fetched verbatim that file is only a launcher stub: it builds an
//! `<appcontentholder class="solitaire">` holding an `<iframe class="embeddedAppFrame"
//! name="solitaire" src="https://98.js.org/programs/js-solitaire/">`, sets the icon to
//! `solitaire.png`, the caption to `Solitaire` and the window to 800×600. It contains
//! no cards, no card metrics and no game strings (and the iframe target itself serves
//! an empty shell page), so the layout, cards and strings below follow the **canonical
//! Windows XP Klondike**: 71×96 cards, a 20px menu bar with *Game* (Deal, Undo,
//! Options, Exit) and *Help* (About Solitaire…), a stock, a draw-one waste, four
//! foundations and seven tableau piles spread across the width on green felt.
//!
//! Nothing ships card art, so every card is painted with [`egui::Painter`]: a white
//! rounded face with a 1px black border, the rank and suit glyph in the top-left
//! corner plus an inverted copy in the bottom-right, and a blue hatched back.
//!
//! Controls: click the stock to draw (or to recycle the waste); click a face-up card
//! to pick it up, then click where it should go; clicking a picked-up single card
//! again (or double-clicking it) sends it to a foundation.
//!
//! The file is split by responsibility: [`Card`]/[`Suit`]/[`Board`] hold state,
//! `impl Solitaire` holds the rules, [`Layout`] holds geometry, and the free
//! functions at the end paint. Rules never paint and painters never mutate state.

use std::time::{Duration, Instant};

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::apps::{place, AppCtx, XpApp};
use crate::ui::fonts;
use crate::ui::menu::{self, DropdownMenu, DropdownState, MenuItem, Symbol};
use crate::ui::theme;

/// Card face size in CSS pixels (the XP Klondike deck).
const CARD_W: f32 = 71.0;
/// Card face height in CSS pixels.
const CARD_H: f32 = 96.0;
/// Menu strip height (same as Minesweeper/Notepad).
const MENU_H: f32 = 20.0;
/// Gap between the client edge and the first/last tableau column.
const MARGIN: f32 = 8.0;
/// Gap above the stock/waste/foundation row.
const TOP_GAP: f32 = 8.0;
/// Gap between the stock row and the tableau row.
const ROW_GAP: f32 = 14.0;
/// Vertical offset between two stacked face-down cards.
const FD_STEP: f32 = 4.0;
/// How far a fanned waste card peeks out to the left (draw-three only).
const WASTE_FAN: f32 = 14.0;
/// Felt colour of a Windows XP Klondike table.
const FELT: u32 = 0x008000;
/// Card red (`♥`/`♦`).
const CARD_RED: u32 = 0xc00000;
/// How many boards the undo history keeps before dropping the oldest.
const HISTORY_LIMIT: usize = 500;

// ---------------------------------------------------------------------------
// Cards
// ---------------------------------------------------------------------------

/// One of the four French suits, in the order a fresh deck is built.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Suit {
    /// `♠`, a black suit.
    Spade,
    /// `♥`, a red suit.
    Heart,
    /// `♦`, a red suit.
    Diamond,
    /// `♣`, a black suit.
    Club,
}

impl Suit {
    /// Every suit, in deck-building order.
    const ALL: [Suit; 4] = [Suit::Spade, Suit::Heart, Suit::Diamond, Suit::Club];

    /// True for the two suits drawn in red.
    fn is_red(self) -> bool {
        matches!(self, Suit::Heart | Suit::Diamond)
    }

    /// The Unicode suit glyph painted on a card face.
    fn glyph(self) -> &'static str {
        match self {
            Suit::Spade => "♠",
            Suit::Heart => "♥",
            Suit::Diamond => "♦",
            Suit::Club => "♣",
        }
    }
}

/// One playing card, face up or face down.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Card {
    /// The card's suit.
    suit: Suit,
    /// 1 = Ace … 13 = King.
    rank: u8,
    /// Whether the face is shown to the player.
    face_up: bool,
}

impl Card {
    /// The corner index text: `A`, `2`…`10`, `J`, `Q`, `K`.
    fn rank_text(self) -> &'static str {
        match self.rank {
            1 => "A",
            2 => "2",
            3 => "3",
            4 => "4",
            5 => "5",
            6 => "6",
            7 => "7",
            8 => "8",
            9 => "9",
            10 => "10",
            11 => "J",
            12 => "Q",
            _ => "K",
        }
    }

    /// The ink for this card's indices: red for hearts/diamonds, black otherwise.
    fn color(self) -> Color32 {
        if self.suit.is_red() {
            theme::rgb(CARD_RED)
        } else {
            Color32::BLACK
        }
    }

    /// Two cards alternate when they are of opposite colours.
    fn alt_color(a: Card, b: Card) -> bool {
        a.suit.is_red() != b.suit.is_red()
    }
}

// ---------------------------------------------------------------------------
// Board
// ---------------------------------------------------------------------------

/// The whole table: stock, waste, the four foundations and the seven piles.
///
/// Cloned wholesale for undo, so it stays a plain value type with no handles.
#[derive(Clone)]
struct Board {
    /// Face-down draw pile; the last element is the top card.
    stock: Vec<Card>,
    /// Face-up discard pile; the last element is the top card.
    waste: Vec<Card>,
    /// One pile per suit, built Ace-up; index 0..4 drawn left to right.
    foundations: [Vec<Card>; 4],
    /// The seven Klondike piles; the last card of each is the exposed one.
    tableau: [Vec<Card>; 7],
}

impl Default for Board {
    /// An empty but valid table, used before the first deal lands.
    fn default() -> Self {
        Self {
            stock: Vec::new(),
            waste: Vec::new(),
            foundations: std::array::from_fn(|_| Vec::new()),
            tableau: std::array::from_fn(|_| Vec::new()),
        }
    }
}

/// A place on the table a card comes from or goes to.
///
/// For [`Spot::Tableau`] the index is the position inside the pile; it only matters
/// when the spot is used as a *source* (a destination is always the pile's top).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Spot {
    /// Stock clicks are handled directly on the stock rect, so this variant is
    /// only ever matched against, never constructed.
    #[allow(dead_code)]
    Stock,
    /// The top of the waste pile.
    Waste,
    /// The top of foundation `n`.
    Foundation(usize),
    /// Card `index` of tableau pile `pile`.
    Tableau(usize, usize),
}

/// A click (or double-click) reported by one card region in a frame.
///
/// Collected while painting because the hit areas are only known once the
/// layout is built; acted on afterwards so painting never mutates the game.
#[derive(Default)]
struct Clicks {
    /// The stock was clicked: draw or recycle.
    stock: bool,
    /// The spot that was single-clicked, if any (last one wins).
    single: Option<Spot>,
    /// The spot that was double-clicked, if any (last one wins).
    double: Option<Spot>,
}

/// The frame-scoped inputs shared by every tableau pile painter.
///
/// Bundled because four of them are identical at every call site; passing one
/// value keeps each painter inside the six-parameter limit and makes the two
/// call sites read the same way.
struct PileScene<'a> {
    /// Geometry for the current client size.
    layout: &'a Layout,
    /// Pointer position, for drop-target highlighting.
    pointer: Option<Pos2>,
    /// The cards currently being dragged, for drop-target highlighting.
    run: Option<&'a [Card]>,
    /// Click accumulator for this frame.
    clicks: &'a mut Clicks,
}

/// True when both spots are two positions of the same pile.
fn same_pile(a: Spot, b: Spot) -> bool {
    match (a, b) {
        (Spot::Tableau(x, _), Spot::Tableau(y, _)) => x == y,
        (Spot::Foundation(x), Spot::Foundation(y)) => x == y,
        _ => false,
    }
}

impl Board {
    /// An unshuffled 52-card deck, all face down.
    fn full_deck() -> Vec<Card> {
        let mut deck = Vec::with_capacity(52);
        for suit in Suit::ALL {
            for rank in 1..=13u8 {
                deck.push(Card {
                    suit,
                    rank,
                    face_up: false,
                });
            }
        }
        deck
    }
}

// ---------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------

/// What the Options page's buttons decided this frame.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OptionsChoice {
    /// Nothing pressed; keep the dialog open.
    None,
    /// OK: commit the staged options and close.
    Accept,
    /// Cancel: close without committing.
    Cancel,
}

/// Which modal dialog is open, if any.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Dialog {
    /// No dialog.
    None,
    /// The `Game → Options` page.
    Options,
    /// The `Help → About` box.
    About,
}

/// The Solitaire application state.
pub struct Solitaire {
    /// Everything on the table.
    board: Board,
    /// Snapshots for *Game → Undo*, newest last.
    history: Vec<Board>,
    /// The run the player has picked up, if any.
    selected: Option<Spot>,
    /// The modal dialog currently shown.
    dialog: Dialog,
    /// Menu-bar open state, owned here so it survives frames.
    dropdown: DropdownState,
    /// `Options → Draw three cards at a time` (default is draw one).
    draw_three: bool,
    /// `Options → Timed game`.
    timed: bool,
    /// When the current timed game started; `None` when the clock is stopped.
    started: Option<Instant>,
    /// Whether all four foundations are complete.
    won: bool,
    /// The winning time, for the congratulations box.
    win_time: Option<Duration>,
    /// xorshift64* state; re-seeded from the clock per launch.
    rng: u64,
}

impl Default for Solitaire {
    /// A fresh shuffled deal, as XP shows when the program opens.
    fn default() -> Self {
        Self {
            board: Board::default(),
            history: Vec::new(),
            selected: None,
            dialog: Dialog::None,
            dropdown: DropdownState::default(),
            draw_three: false,
            timed: false,
            started: None,
            won: false,
            win_time: None,
            rng: seed(),
        }
        .dealt()
    }
}

impl Solitaire {
    /// Deals the first hand and returns the app, so `Default` can stay a literal.
    fn dealt(mut self) -> Self {
        self.deal();
        self
    }

    // ---- shuffling ---------------------------------------------------------

    /// Advances the xorshift64* generator and returns the new value.
    fn next_rand(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    /// A fresh shuffle, dealt into the seven tableau piles.
    fn deal(&mut self) {
        let deck = self.shuffled_deck();
        let (tableau, stock) = Self::deal_tableau(deck);

        self.board = Board {
            stock,
            waste: Vec::new(),
            foundations: std::array::from_fn(|_| Vec::new()),
            tableau,
        };
        self.history.clear();
        self.selected = None;
        self.won = false;
        self.win_time = None;
        self.started = self.timed.then(Instant::now);
    }

    /// Returns a full deck shuffled with Fisher–Yates.
    fn shuffled_deck(&mut self) -> Vec<Card> {
        let mut deck = Board::full_deck();
        for i in (1..deck.len()).rev() {
            let j = (self.next_rand() % (i as u64 + 1)) as usize;
            deck.swap(i, j);
        }
        deck
    }

    /// Deals the top 28 cards into the tableau and returns the rest as stock.
    ///
    /// Pile `n` receives `n + 1` cards and only its last card is turned up,
    /// which is what makes the Klondike opening position playable.
    fn deal_tableau(deck: Vec<Card>) -> ([Vec<Card>; 7], Vec<Card>) {
        let mut tableau: [Vec<Card>; 7] = std::array::from_fn(|_| Vec::new());
        let mut idx = 0usize;
        for (pile, column) in tableau.iter_mut().enumerate() {
            for slot in 0..=pile {
                let mut card = deck[idx];
                idx += 1;
                card.face_up = slot == pile;
                column.push(card);
            }
        }
        let stock = deck[idx..].to_vec();
        (tableau, stock)
    }

    // ---- drawing from the stock -------------------------------------------

    /// Stock click: turn over one (or three) cards, or recycle the waste.
    fn draw(&mut self) {
        if self.board.stock.is_empty() {
            self.recycle_waste();
        } else {
            self.turn_from_stock();
        }
        self.selected = None;
    }

    /// Turns the waste packet back into a face-down stock.
    ///
    /// The packet is reversed so the card the player saw on top becomes the
    /// bottom of the new stock, preserving the order they expect.
    fn recycle_waste(&mut self) {
        if self.board.waste.is_empty() {
            return;
        }
        self.push_history();
        let mut stock = Vec::with_capacity(self.board.waste.len());
        for card in self.board.waste.iter().rev() {
            stock.push(Card {
                face_up: false,
                ..*card
            });
        }
        self.board.stock = stock;
        self.board.waste.clear();
    }

    /// Moves one card, or three in draw-three mode, from stock to waste.
    fn turn_from_stock(&mut self) {
        self.push_history();
        let count = if self.draw_three { 3 } else { 1 };
        for _ in 0..count {
            let Some(mut card) = self.board.stock.pop() else {
                break;
            };
            card.face_up = true;
            self.board.waste.push(card);
        }
    }

    // ---- rules -------------------------------------------------------------

    /// The card at `spot`, or `None` when the pile is empty or the spot is stale.
    fn card_at(&self, spot: Spot) -> Option<Card> {
        match spot {
            Spot::Stock => self.board.stock.last().copied(),
            Spot::Waste => self.board.waste.last().copied(),
            Spot::Foundation(i) => self
                .board
                .foundations
                .get(i)
                .and_then(|f| f.last().copied()),
            Spot::Tableau(p, i) => self.board.tableau.get(p).and_then(|t| t.get(i)).copied(),
        }
    }

    /// True when the run starting at `spot` may be picked up.
    ///
    /// Every face-up tail of a tableau pile is a legal run here (the deal and the
    /// move rules guarantee it), but it is validated so a malformed state can
    /// never be dragged around.
    fn can_pick(&self, spot: Spot) -> bool {
        match spot {
            Spot::Stock => false,
            Spot::Waste => !self.board.waste.is_empty(),
            Spot::Foundation(i) => self.board.foundations.get(i).is_some_and(|f| !f.is_empty()),
            Spot::Tableau(p, i) => self.tableau_run_is_valid(p, i),
        }
    }

    /// True when `pile[i..]` is face-up, descending and alternating in colour.
    fn tableau_run_is_valid(&self, p: usize, i: usize) -> bool {
        let Some(pile) = self.board.tableau.get(p) else {
            return false;
        };
        if i >= pile.len() || !pile[i].face_up {
            return false;
        }
        (i..pile.len().saturating_sub(1))
            .all(|j| pile[j].rank == pile[j + 1].rank + 1 && Card::alt_color(pile[j], pile[j + 1]))
    }

    /// True when `run` (all face-up, contiguous) may be dropped on `dst`.
    fn can_drop(&self, dst: Spot, run: &[Card]) -> bool {
        let Some(first) = run.first().copied() else {
            return false;
        };
        match dst {
            Spot::Stock | Spot::Waste => false,
            Spot::Foundation(i) => self.can_drop_on_foundation(i, run, first),
            Spot::Tableau(p, _) => self.can_drop_on_tableau(p, first),
        }
    }

    /// Foundation rule: one card, same suit, ascending from the Ace.
    fn can_drop_on_foundation(&self, i: usize, run: &[Card], first: Card) -> bool {
        if run.len() != 1 {
            return false;
        }
        let Some(slot) = self.board.foundations.get(i) else {
            return false;
        };
        match slot.last() {
            None => first.rank == 1,
            Some(top) => first.suit == top.suit && first.rank == top.rank + 1,
        }
    }

    /// Tableau rule: a King on an empty pile, otherwise one lower and opposite colour.
    fn can_drop_on_tableau(&self, p: usize, first: Card) -> bool {
        let Some(pile) = self.board.tableau.get(p) else {
            return false;
        };
        match pile.last() {
            None => first.rank == 13,
            Some(top) => top.face_up && Card::alt_color(*top, first) && first.rank + 1 == top.rank,
        }
    }

    /// Lifts the run at `spot`, flipping the card that becomes exposed.
    fn pick_up(&mut self, spot: Spot) -> Vec<Card> {
        match spot {
            Spot::Stock => Vec::new(),
            Spot::Waste => self.board.waste.pop().into_iter().collect(),
            Spot::Foundation(i) => self
                .board
                .foundations
                .get_mut(i)
                .and_then(|f| f.pop())
                .into_iter()
                .collect(),
            Spot::Tableau(p, i) => self.lift_tableau_run(p, i),
        }
    }

    /// Splits `pile[i..]` off the tableau and turns up the newly exposed card.
    fn lift_tableau_run(&mut self, p: usize, i: usize) -> Vec<Card> {
        let Some(pile) = self.board.tableau.get_mut(p) else {
            return Vec::new();
        };
        let run = pile.split_off(i);
        if let Some(top) = pile.last_mut() {
            top.face_up = true;
        }
        run
    }

    /// Appends `run` to the pile named by `dst`; stock and waste are not sinks.
    fn drop_run(&mut self, dst: Spot, run: Vec<Card>) {
        match dst {
            Spot::Foundation(i) => {
                if let Some(slot) = self.board.foundations.get_mut(i) {
                    slot.extend(run);
                }
            }
            Spot::Tableau(p, _) => {
                if let Some(pile) = self.board.tableau.get_mut(p) {
                    pile.extend(run);
                }
            }
            Spot::Stock | Spot::Waste => {}
        }
    }

    /// Records the current board for undo, dropping the oldest past the limit.
    fn push_history(&mut self) {
        self.history.push(self.board.clone());
        if self.history.len() > HISTORY_LIMIT {
            self.history.remove(0);
        }
    }

    /// Restores the previous board, if any, and restarts the clock when needed.
    fn undo(&mut self) {
        let Some(previous) = self.history.pop() else {
            return;
        };
        self.board = previous;
        self.selected = None;
        self.won = false;
        self.win_time = None;
        if self.timed && self.started.is_none() {
            self.started = Some(Instant::now());
        }
    }

    /// Marks the game won once all four foundations hold thirteen cards.
    fn check_win(&mut self) {
        if !self.board.foundations.iter().all(|f| f.len() == 13) {
            return;
        }
        self.won = true;
        self.win_time = self.started.map(|s| s.elapsed());
        self.started = None;
    }

    /// Moves the run at `src` onto `dst` when the rules allow it.
    fn try_move(&mut self, src: Spot, dst: Spot) -> bool {
        if same_pile(src, dst) || !self.can_pick(src) {
            return false;
        }
        let run = self.run_at(src);
        if !self.can_drop(dst, &run) {
            return false;
        }
        self.push_history();
        let run = self.pick_up(src);
        self.drop_run(dst, run);
        self.selected = None;
        self.check_win();
        true
    }

    /// The cards a move from `src` would carry, without mutating the board.
    fn run_at(&self, src: Spot) -> Vec<Card> {
        match src {
            Spot::Stock => Vec::new(),
            Spot::Waste => self.board.waste.last().copied().into_iter().collect(),
            Spot::Foundation(i) => self
                .board
                .foundations
                .get(i)
                .and_then(|f| f.last().copied())
                .into_iter()
                .collect(),
            Spot::Tableau(p, i) => self
                .board
                .tableau
                .get(p)
                .map(|pile| pile[i..].to_vec())
                .unwrap_or_default(),
        }
    }

    /// Windows Solitaire's double-click (and the second click on a picked-up card):
    /// fly a lone card to the first foundation that accepts it.
    fn auto_foundation(&mut self, src: Spot) -> bool {
        if matches!(src, Spot::Stock | Spot::Foundation(_)) || !self.can_pick(src) {
            return false;
        }
        if !self.is_exposed_card(src) {
            return false;
        }
        let Some(card) = self.card_at(src) else {
            return false;
        };
        self.first_accepting_foundation(card)
            .map(|slot| self.try_move(src, Spot::Foundation(slot)))
            .unwrap_or(false)
    }

    /// True when `src` is the top card of its tableau pile.
    ///
    /// Only exposed cards may fly to a foundation: sending a buried card would
    /// tear the pile apart.
    fn is_exposed_card(&self, src: Spot) -> bool {
        let Spot::Tableau(p, i) = src else {
            return true;
        };
        self.board
            .tableau
            .get(p)
            .is_some_and(|pile| i + 1 == pile.len())
    }

    /// Index of the first foundation that would accept `card`, if any.
    fn first_accepting_foundation(&self, card: Card) -> Option<usize> {
        (0..4).find(|slot| self.can_drop(Spot::Foundation(*slot), &[card]))
    }

    /// A click that is neither the stock nor a double-click.
    fn click(&mut self, spot: Spot) {
        if self.selected == Some(spot) {
            self.click_selected_again(spot);
            return;
        }
        let picked = self.selected;
        if picked.is_some_and(|src| self.try_move(src, spot)) {
            return;
        }
        self.selected = self.can_pick(spot).then_some(spot);
    }

    /// Clicking the picked-up card again is the short form of "send it up".
    fn click_selected_again(&mut self, spot: Spot) {
        if !self.auto_foundation(spot) {
            self.selected = None;
        }
    }

    // ---- layout ------------------------------------------------------------

    /// The cards of the current selection, for drop-target highlighting.
    fn selected_run(&self) -> Option<Vec<Card>> {
        match self.selected? {
            Spot::Waste => self.board.waste.last().copied().map(|c| vec![c]),
            Spot::Foundation(i) => self
                .board
                .foundations
                .get(i)
                .and_then(|f| f.last().copied())
                .map(|c| vec![c]),
            Spot::Tableau(p, i) => self
                .board
                .tableau
                .get(p)
                .map(|pile| pile[i.min(pile.len())..].to_vec())
                .filter(|run| !run.is_empty()),
            Spot::Stock => None,
        }
    }

    /// True when `spot` is a legal destination currently under the pointer.
    fn is_drop_target(
        &self,
        spot: Spot,
        rect: Rect,
        run: Option<&[Card]>,
        pointer: Option<Pos2>,
    ) -> bool {
        let (Some(run), Some(pos)) = (run, pointer) else {
            return false;
        };
        !run.is_empty() && rect.contains(pos) && self.can_drop(spot, run)
    }

    // ---- menus -------------------------------------------------------------

    /// The `Game` and `Help` menus, rebuilt each frame so disabled states are live.
    fn menus(&self) -> Vec<DropdownMenu> {
        vec![
            DropdownMenu {
                label: "Game",
                items: vec![
                    menu_item("Deal", false),
                    menu_item("Undo", self.history.is_empty()),
                    MenuItem::Separator,
                    menu_item("Options...", false),
                    MenuItem::Separator,
                    menu_item("Exit", false),
                ],
            },
            DropdownMenu {
                label: "Help",
                items: vec![menu_item("About Solitaire...", false)],
            },
        ]
    }

    /// Applies a menu choice; unknown labels are ignored.
    fn apply_menu_choice(&mut self, item: &str, ctx: &mut AppCtx) {
        match item {
            "Deal" => self.deal(),
            "Undo" => self.undo(),
            "Options..." => self.dialog = Dialog::Options,
            "About Solitaire..." => self.dialog = Dialog::About,
            "Exit" => ctx.request_close(),
            _ => {}
        }
    }

    // ---- dialogs -----------------------------------------------------------

    /// Draws whichever modal is open over the felt.
    fn draw_dialog(&mut self, ui: &mut Ui, area: Rect, user: &str) {
        let dialog = self.dialog;
        let size = if dialog == Dialog::About {
            Vec2::new(344.0, 208.0)
        } else {
            Vec2::new(312.0, 178.0)
        };
        let title = if dialog == Dialog::About {
            "About Solitaire"
        } else {
            "Options"
        };
        let rect = draw_dialog_panel(ui, area, size, title);

        let mut close = false;
        match dialog {
            Dialog::About => close = self.draw_about_page(ui, rect, user),
            Dialog::Options => close = self.draw_options_page(ui, rect),
            Dialog::None => {}
        }
        if close {
            self.dialog = Dialog::None;
        }
    }

    /// The About page: version block plus an OK button.
    fn draw_about_page(&self, ui: &mut Ui, rect: Rect, user: &str) -> bool {
        ui.painter().text(
            Pos2::new(rect.left() + 16.0, rect.top() + 34.0),
            Align2::LEFT_TOP,
            format!(
                "Solitaire\nMicrosoft Windows XP\nVersion 5.1\n\n\
                 This product is licensed to:\n{user}\n\n\
                 Rust port of Reborn XP's js/apps/sol.js."
            ),
            FontId::proportional(12.0),
            Color32::BLACK,
        );
        let ok = Rect::from_min_size(
            Pos2::new(rect.center().x - 37.0, rect.bottom() - 31.0),
            Vec2::new(75.0, 23.0),
        );
        xp_button(ui, ok, "OK", "about-ok")
    }

    /// The Options page: draw-one/draw-three radios, the timed-game box, OK/Cancel.
    ///
    /// Edits are staged locally and only committed by OK, so Cancel is honest.
    fn draw_options_page(&mut self, ui: &mut Ui, rect: Rect) -> bool {
        let mut draw_three = self.draw_three;
        let mut timed = self.timed;
        let painter = ui.painter().clone();

        painter.text(
            Pos2::new(rect.left() + 14.0, rect.top() + 34.0),
            Align2::LEFT_CENTER,
            "Draw",
            FontId::proportional(12.0),
            Color32::BLACK,
        );
        if draw_choice(
            ui,
            rect,
            50.0,
            "One card at a time",
            !draw_three,
            "draw-one",
        ) {
            draw_three = false;
        }
        if draw_choice(
            ui,
            rect,
            70.0,
            "Three cards at a time",
            draw_three,
            "draw-three",
        ) {
            draw_three = true;
        }

        let clock = Rect::from_min_size(
            Pos2::new(rect.left() + 24.0, rect.top() + 98.0),
            Vec2::new(220.0, 18.0),
        );
        if checkbox(ui, clock, "Timed game", timed, "timed") {
            timed = !timed;
        }

        match self.draw_options_buttons(ui, rect) {
            OptionsChoice::Accept => {
                self.commit_options(draw_three, timed);
                true
            }
            OptionsChoice::Cancel => true,
            OptionsChoice::None => false,
        }
    }

    /// Draws OK and Cancel for the Options page and reports which was pressed.
    fn draw_options_buttons(&self, ui: &mut Ui, rect: Rect) -> OptionsChoice {
        let ok = Rect::from_min_size(
            Pos2::new(rect.right() - 164.0, rect.bottom() - 31.0),
            Vec2::new(75.0, 23.0),
        );
        let cancel = Rect::from_min_size(
            Pos2::new(rect.right() - 83.0, rect.bottom() - 31.0),
            Vec2::new(75.0, 23.0),
        );
        let accepted = xp_button(ui, ok, "OK", "options-ok");
        let cancelled = xp_button(ui, cancel, "Cancel", "options-cancel");
        if accepted {
            OptionsChoice::Accept
        } else if cancelled {
            OptionsChoice::Cancel
        } else {
            OptionsChoice::None
        }
    }

    /// Applies the Options page's staged values and restarts the clock if needed.
    fn commit_options(&mut self, draw_three: bool, timed: bool) {
        self.draw_three = draw_three;
        if timed != self.timed {
            self.timed = timed;
            self.started = timed.then(Instant::now);
        }
    }

    /// The congratulations box shown when all foundations are complete.
    fn draw_won(&mut self, ui: &mut Ui, area: Rect) {
        let rect = draw_dialog_panel(ui, area, Vec2::new(344.0, 152.0), "Solitaire");
        let painter = ui.painter().clone();
        painter.text(
            Pos2::new(rect.left() + 16.0, rect.top() + 38.0),
            Align2::LEFT_TOP,
            "Congratulations, you won!",
            fonts::bold(13.0),
            Color32::BLACK,
        );
        painter.text(
            Pos2::new(rect.left() + 16.0, rect.top() + 62.0),
            Align2::LEFT_TOP,
            "All four suits are built up to the King.",
            FontId::proportional(12.0),
            Color32::BLACK,
        );
        self.draw_win_time(&painter, rect);
        self.draw_won_buttons(ui, rect);
    }

    /// The "Time: m:ss" line, when the game was timed.
    fn draw_win_time(&self, painter: &egui::Painter, rect: Rect) {
        let Some(time) = self.win_time else {
            return;
        };
        painter.text(
            Pos2::new(rect.left() + 16.0, rect.top() + 84.0),
            Align2::LEFT_TOP,
            format!("Time: {}", fmt_time(time)),
            FontId::proportional(12.0),
            Color32::BLACK,
        );
    }

    /// Deal Again and Close for the congratulations box.
    fn draw_won_buttons(&mut self, ui: &mut Ui, rect: Rect) {
        let again = Rect::from_min_size(
            Pos2::new(rect.right() - 176.0, rect.bottom() - 31.0),
            Vec2::new(92.0, 23.0),
        );
        let close = Rect::from_min_size(
            Pos2::new(rect.right() - 79.0, rect.bottom() - 31.0),
            Vec2::new(67.0, 23.0),
        );
        if xp_button(ui, again, "Deal Again", "won-deal") {
            self.deal();
        }
        if xp_button(ui, close, "Close", "won-close") {
            self.won = false;
        }
    }
}

impl XpApp for Solitaire {
    /// `wm.setSize(window, "800", "600")` in `sol.js`.
    fn natural_size(&self) -> Option<Vec2> {
        Some(Vec2::new(800.0, 600.0))
    }

    /// Paints the table, then applies at most one click and the overlays.
    fn ui(&mut self, ui: &mut Ui, ctx: &mut AppCtx) {
        let area = ctx.content_rect;
        let felt = paint_table(ui, area);
        let layout = Layout::new(felt);
        let pointer = ui.ctx().input(|i| i.pointer.hover_pos());
        let run = self.selected_run();
        let modal = self.dialog != Dialog::None || self.won;

        let mut clicks = Clicks::default();
        self.draw_stock(ui, &layout, &mut clicks);
        self.draw_waste(ui, &layout, &mut clicks);
        self.draw_foundations(ui, &layout, pointer, run.as_deref(), &mut clicks);
        self.draw_tableau(ui, &layout, pointer, run.as_deref(), &mut clicks);

        if !modal {
            self.act_on_clicks(&clicks);
        }

        if self.won {
            self.draw_won(ui, felt);
        } else if self.dialog != Dialog::None {
            self.draw_dialog(ui, felt, &ctx.user_name);
        }

        self.draw_clock(ui, felt);
        let clicked = draw_menu_bar(ui, ctx, area, self.menus(), &mut self.dropdown);
        if let Some(item) = clicked {
            self.apply_menu_choice(&item, ctx);
        }
    }
}

impl Solitaire {
    /// Draws the stock pile and records a click on it.
    fn draw_stock(&self, ui: &mut Ui, layout: &Layout, clicks: &mut Clicks) {
        let painter = ui.painter().clone();
        let rect = layout.slot(0, layout.top);
        let response = ui.interact(rect, Id::new(("sol-stock",)), Sense::click());
        clicks.stock |= response.clicked();

        if !self.board.stock.is_empty() {
            draw_back(&painter, rect);
            return;
        }
        draw_slot(&painter, rect);
        if !self.board.waste.is_empty() {
            draw_recycle(&painter, rect.center(), 13.0, white_alpha(170));
        }
    }

    /// Draws the fanned waste pile; only the top card is interactive.
    fn draw_waste(&self, ui: &mut Ui, layout: &Layout, clicks: &mut Clicks) {
        let painter = ui.painter().clone();
        let rect = layout.slot(1, layout.top);
        let len = self.board.waste.len();
        if len == 0 {
            draw_slot(&painter, rect);
            return;
        }

        let visible = if self.draw_three { len.min(3) } else { 1 };
        for k in 0..visible {
            let card = self.board.waste[len - visible + k];
            let r = fanned_waste_rect(rect, visible, k);
            let picked = self.selected == Some(Spot::Waste) && k == visible - 1;
            draw_card(&painter, r, card, picked);
            if k == visible - 1 {
                record_waste_click(ui, r, clicks);
            }
        }
    }

    /// Draws the four foundations and their drop hints.
    fn draw_foundations(
        &self,
        ui: &mut Ui,
        layout: &Layout,
        pointer: Option<Pos2>,
        run: Option<&[Card]>,
        clicks: &mut Clicks,
    ) {
        for i in 0..4usize {
            let rect = layout.slot(3 + i, layout.top);
            self.draw_foundation(ui, i, rect, pointer, run);
            record_foundation_click(ui, i, rect, clicks);
        }
    }

    /// Draws one foundation slot, its top card, and the "A" watermark when empty.
    fn draw_foundation(
        &self,
        ui: &Ui,
        index: usize,
        rect: Rect,
        pointer: Option<Pos2>,
        run: Option<&[Card]>,
    ) {
        let painter = ui.painter();
        let Some(card) = self
            .board
            .foundations
            .get(index)
            .and_then(|f| f.last().copied())
        else {
            draw_slot(painter, rect);
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "A",
                FontId::proportional(26.0),
                white_alpha(70),
            );
            return;
        };

        if self.is_drop_target(Spot::Foundation(index), rect, run, pointer) {
            draw_drop_hint(painter, rect);
        }
        draw_card(
            painter,
            rect,
            card,
            self.selected == Some(Spot::Foundation(index)),
        );
    }

    /// Draws every tableau pile and records clicks on its cards.
    fn draw_tableau(
        &self,
        ui: &mut Ui,
        layout: &Layout,
        pointer: Option<Pos2>,
        run: Option<&[Card]>,
        clicks: &mut Clicks,
    ) {
        let mut scene = PileScene {
            layout,
            pointer,
            run,
            clicks,
        };
        for p in 0..7usize {
            if self.board.tableau[p].is_empty() {
                self.draw_empty_pile(ui, &mut scene, p);
                continue;
            }
            self.draw_pile(ui, &mut scene, p);
        }
    }

    /// Draws an empty tableau slot, which only accepts Kings and clicks.
    fn draw_empty_pile(&self, ui: &mut Ui, scene: &mut PileScene, pile: usize) {
        let painter = ui.painter().clone();
        let rect = scene.layout.slot(pile, scene.layout.tab);
        draw_slot(&painter, rect);
        if self.is_drop_target(Spot::Tableau(pile, 0), rect, scene.run, scene.pointer) {
            draw_drop_hint(&painter, rect);
        }
        let id = Id::new(("sol-tab", pile, usize::MAX));
        if ui.interact(rect, id, Sense::click()).clicked() {
            scene.clicks.single = Some(Spot::Tableau(pile, 0));
        }
    }

    /// Draws a non-empty pile: the last card is the drop target and each card is hit-tested.
    fn draw_pile(&self, ui: &mut Ui, scene: &mut PileScene, pile_index: usize) {
        let painter = ui.painter().clone();
        let pile = &self.board.tableau[pile_index];

        for (i, card) in pile.iter().enumerate() {
            let rect = scene.layout.tableau_card(pile_index, pile, i);
            let is_top = i + 1 == pile.len();
            let targeted = is_top
                && self.is_drop_target(
                    Spot::Tableau(pile_index, i),
                    rect,
                    scene.run,
                    scene.pointer,
                );
            if targeted {
                draw_drop_hint(&painter, rect);
            }
            let picked = matches!(
                self.selected,
                Some(Spot::Tableau(sp, si)) if sp == pile_index && si <= i
            );
            draw_card(&painter, rect, *card, picked);
            record_tableau_click(ui, pile_index, i, rect, &mut *scene.clicks);
        }
    }

    /// Applies at most one click, in stock → double → single precedence.
    fn act_on_clicks(&mut self, clicks: &Clicks) {
        if clicks.stock {
            self.draw();
            return;
        }
        if let Some(spot) = clicks.double {
            let _ = self.auto_foundation(spot);
            return;
        }
        if let Some(spot) = clicks.single {
            self.click(spot);
        }
    }

    /// Draws the running clock in the bottom-left of a timed game.
    fn draw_clock(&self, ui: &Ui, felt: Rect) {
        if !self.timed || self.won {
            return;
        }
        let Some(start) = self.started else {
            return;
        };
        ui.painter().text(
            Pos2::new(felt.left() + 6.0, felt.bottom() - 6.0),
            Align2::LEFT_BOTTOM,
            format!("Time: {}", fmt_time(start.elapsed())),
            FontId::proportional(11.0),
            Color32::WHITE,
        );
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
}

// ---------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------

/// Column pitch and stacking steps for the current client size.
struct Layout {
    /// x of the first column.
    left: f32,
    /// Distance between two tableau column origins.
    step: f32,
    /// y of the stock/waste/foundation row.
    top: f32,
    /// y of the tableau row.
    tab: f32,
    /// Vertical offset between two stacked face-up cards.
    fu: f32,
    /// Vertical offset between two stacked face-down cards.
    fd: f32,
}

impl Layout {
    /// Derives the table geometry from the felt rectangle.
    fn new(area: Rect) -> Self {
        let left = area.left() + MARGIN;
        let step = ((area.width() - 2.0 * MARGIN - CARD_W) / 6.0).max(CARD_W + 4.0);
        let top = area.top() + TOP_GAP;
        let tab = top + CARD_H + ROW_GAP;
        let fu = Self::face_up_step(area, tab);
        Self {
            left,
            step,
            top,
            tab,
            fu,
            fd: FD_STEP,
        }
    }

    /// How far face-up cards fan out, given the space left below the tableau row.
    ///
    /// The worst case is a pile of six face-down cards and twelve face-up steps;
    /// the result is clamped so cards never overlap into unreadable slivers.
    fn face_up_step(area: Rect, tab: f32) -> f32 {
        let room = (area.bottom() - MARGIN - tab - CARD_H).max(0.0);
        ((room - 6.0 * FD_STEP) / 12.0).clamp(6.0, 20.0)
    }

    /// x of `column`.
    fn col(&self, column: usize) -> f32 {
        self.left + self.step * column as f32
    }

    /// A full-size card slot at `column` on row `y`.
    fn slot(&self, column: usize, y: f32) -> Rect {
        Rect::from_min_size(Pos2::new(self.col(column), y), Vec2::new(CARD_W, CARD_H))
    }

    /// The rect of card `index` in `pile`, accounting for face-down and face-up steps.
    fn tableau_card(&self, column: usize, pile: &[Card], index: usize) -> Rect {
        let mut y = self.tab;
        for card in pile.iter().take(index) {
            y += if card.face_up { self.fu } else { self.fd };
        }
        Rect::from_min_size(Pos2::new(self.col(column), y), Vec2::new(CARD_W, CARD_H))
    }
}

/// The rect of the `k`-th visible waste card inside `base`.
fn fanned_waste_rect(base: Rect, visible: usize, k: usize) -> Rect {
    let offset = Vec2::new(-((visible - 1 - k) as f32) * WASTE_FAN, 0.0);
    base.translate(offset)
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

/// Fills the client area and returns the felt rectangle below the menu strip.
fn paint_table(ui: &Ui, area: Rect) -> Rect {
    let painter = ui.painter();
    painter.rect_filled(area, 0.0, theme::rgb(0xece9d8));
    let felt = Rect::from_min_max(Pos2::new(area.left(), area.top() + MENU_H), area.max);
    painter.rect_filled(felt, 0.0, theme::rgb(FELT));
    felt
}

/// Draws the menu bar last so its popups sit above the cards.
fn draw_menu_bar(
    ui: &mut Ui,
    ctx: &mut AppCtx,
    area: Rect,
    menus: Vec<DropdownMenu>,
    dropdown: &mut DropdownState,
) -> Option<String> {
    place(ui, area, |ui| {
        menu::menu_bar(ui, ctx.assets, dropdown, &menus, MENU_H)
    })
}

/// One enabled menu entry with no icon, hotkey or symbol.
fn menu_item(text: &str, disabled: bool) -> MenuItem {
    MenuItem::Item {
        icon: "",
        text: text.to_owned(),
        hotkey: String::new(),
        disabled,
        symbol: Symbol::None,
    }
}

/// Draws the dimmed backdrop, the dialog frame and its title strip; returns the frame.
fn draw_dialog_panel(ui: &Ui, area: Rect, size: Vec2, title: &str) -> Rect {
    let painter = ui.painter().clone();
    painter.rect_filled(area, 0.0, Color32::from_rgba_unmultiplied(0, 0, 0, 90));
    let rect = Rect::from_center_size(area.center(), size);
    painter.rect_filled(rect, 0.0, theme::rgb(0xd4d0c8));
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, Color32::from_gray(0x80)),
        StrokeKind::Inside,
    );

    let strip = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 20.0));
    painter.rect_filled(strip, 0.0, theme::rgb(0x0a246a));
    painter.text(
        Pos2::new(strip.left() + 6.0, strip.center().y),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(12.0),
        Color32::WHITE,
    );
    rect
}

/// Records a double-click or click on the waste pile.
fn record_waste_click(ui: &mut Ui, rect: Rect, clicks: &mut Clicks) {
    let response = ui.interact(rect, Id::new(("sol-waste",)), Sense::click());
    if response.double_clicked() {
        clicks.double = Some(Spot::Waste);
    } else if response.clicked() {
        clicks.single = Some(Spot::Waste);
    }
}

/// Records a double-click or click on foundation `index`.
fn record_foundation_click(ui: &mut Ui, index: usize, rect: Rect, clicks: &mut Clicks) {
    let response = ui.interact(rect, Id::new(("sol-found", index)), Sense::click());
    if response.double_clicked() {
        clicks.double = Some(Spot::Foundation(index));
    } else if response.clicked() {
        clicks.single = Some(Spot::Foundation(index));
    }
}

/// Records a double-click or click on card `index` of tableau `pile`.
fn record_tableau_click(ui: &mut Ui, pile: usize, index: usize, rect: Rect, clicks: &mut Clicks) {
    let response = ui.interact(rect, Id::new(("sol-tab", pile, index)), Sense::click());
    if response.double_clicked() {
        clicks.double = Some(Spot::Tableau(pile, index));
    } else if response.clicked() {
        clicks.single = Some(Spot::Tableau(pile, index));
    }
}

/// A white with the given alpha, for slot outlines and watermarks.
fn white_alpha(a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, a)
}

/// Formats a duration as `m:ss`.
fn fmt_time(time: Duration) -> String {
    let secs = time.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The outline of an empty pile.
fn draw_slot(painter: &egui::Painter, rect: Rect) {
    painter.rect_stroke(
        rect,
        3.0,
        Stroke::new(1.0, white_alpha(110)),
        StrokeKind::Inside,
    );
}

/// A thin white outline over a legal drop target.
fn draw_drop_hint(painter: &egui::Painter, rect: Rect) {
    painter.rect_stroke(
        rect,
        3.0,
        Stroke::new(2.0, white_alpha(210)),
        StrokeKind::Inside,
    );
}

/// Card face or back, with the picked-up ring when selected.
fn draw_card(painter: &egui::Painter, rect: Rect, card: Card, picked: bool) {
    if !card.face_up {
        draw_back(painter, rect);
        return;
    }
    draw_face(painter, rect, card);
    if picked {
        painter.rect_stroke(
            rect.shrink(1.0),
            3.0,
            Stroke::new(2.0, theme::rgb(0x000080)),
            StrokeKind::Inside,
        );
    }
}

/// The white face, its border, and both corner indices.
fn draw_face(painter: &egui::Painter, rect: Rect, card: Card) {
    painter.rect_filled(rect, 3.0, Color32::WHITE);
    painter.rect_stroke(
        rect,
        3.0,
        Stroke::new(1.0, Color32::BLACK),
        StrokeKind::Inside,
    );
    draw_top_left_index(painter, rect, card);
    draw_bottom_right_index(painter, rect, card);
}

/// The rank above the suit, in the top-left corner.
fn draw_top_left_index(painter: &egui::Painter, rect: Rect, card: Card) {
    let color = card.color();
    painter.text(
        Pos2::new(rect.left() + 4.0, rect.top() + 2.0),
        Align2::LEFT_TOP,
        card.rank_text(),
        FontId::proportional(15.0),
        color,
    );
    painter.text(
        Pos2::new(rect.left() + 4.0, rect.top() + 19.0),
        Align2::LEFT_TOP,
        card.suit.glyph(),
        FontId::proportional(14.0),
        color,
    );
}

/// The rotated copy: suit above rank, in the bottom-right corner.
fn draw_bottom_right_index(painter: &egui::Painter, rect: Rect, card: Card) {
    let color = card.color();
    painter.text(
        Pos2::new(rect.right() - 4.0, rect.bottom() - 2.0),
        Align2::RIGHT_BOTTOM,
        card.rank_text(),
        FontId::proportional(15.0),
        color,
    );
    painter.text(
        Pos2::new(rect.right() - 4.0, rect.bottom() - 19.0),
        Align2::RIGHT_BOTTOM,
        card.suit.glyph(),
        FontId::proportional(14.0),
        color,
    );
}

/// A face-down card: white border around a blue hatched field.
fn draw_back(painter: &egui::Painter, rect: Rect) {
    painter.rect_filled(rect, 3.0, Color32::WHITE);
    let inner = rect.shrink(3.0);
    painter.rect_filled(inner, 2.0, theme::rgb(0x3653a4));
    draw_hatching(painter, inner);
    painter.rect_stroke(
        inner,
        2.0,
        Stroke::new(1.0, Color32::WHITE),
        StrokeKind::Inside,
    );
    painter.rect_stroke(
        rect,
        3.0,
        Stroke::new(1.0, Color32::BLACK),
        StrokeKind::Inside,
    );
}

/// The diagonal pinstripes of a card back, clipped to the inner field.
fn draw_hatching(painter: &egui::Painter, inner: Rect) {
    let hatch = painter.with_clip_rect(inner);
    let mut x = inner.left() - inner.height();
    while x < inner.right() {
        hatch.line_segment(
            [
                Pos2::new(x, inner.bottom()),
                Pos2::new(x + inner.height(), inner.top()),
            ],
            Stroke::new(1.0, theme::rgb(0x8fa6d8)),
        );
        x += 5.0;
    }
}

/// The recycling arrow shown on an empty stock pile.
fn draw_recycle(painter: &egui::Painter, center: Pos2, radius: f32, color: Color32) {
    let start = -std::f32::consts::FRAC_PI_2;
    let sweep = std::f32::consts::TAU * 0.78;
    let steps = 28usize;

    let mut points = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let angle = start + sweep * (i as f32 / steps as f32);
        points.push(Pos2::new(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        ));
    }
    painter.add(egui::Shape::line(points, Stroke::new(2.0, color)));
    draw_recycle_arrowhead(painter, center, radius, start + sweep, color);
}

/// The solid triangular head at the end of the recycling arc.
fn draw_recycle_arrowhead(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    angle: f32,
    color: Color32,
) {
    let tip = Pos2::new(
        center.x + radius * angle.cos(),
        center.y + radius * angle.sin(),
    );
    let along = Vec2::new(-angle.sin(), angle.cos());
    let across = Vec2::new(angle.cos(), angle.sin());
    let size = radius * 0.5;
    let base = tip - along * size;
    painter.add(egui::Shape::convex_polygon(
        vec![tip, base + across * size * 0.6, base - across * size * 0.6],
        color,
        Stroke::NONE,
    ));
}

/// An XP push button; returns `true` when clicked.
fn xp_button(ui: &mut Ui, rect: Rect, label: &str, salt: &'static str) -> bool {
    let response = ui.interact(rect, Id::new(("sol-btn", salt)), Sense::click());
    let hovered = response.hovered();
    let (top, bottom) = if hovered {
        (theme::rgb(0xfdf5e8), theme::rgb(0xf6cf9c))
    } else {
        (theme::rgb(0xf7f7f4), theme::rgb(0xdedfd7))
    };
    theme::vgrad(ui.painter(), rect, top, bottom);
    ui.painter().rect_stroke(
        rect,
        3.0,
        Stroke::new(1.0, theme::rgb(0x003c74)),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        fonts::bold(11.0),
        Color32::BLACK,
    );
    response.clicked()
}

/// One radio row on the Options page; returns `true` when clicked.
///
/// The callers pass an absolute row y inside the dialog, because XP's Options
/// page lays the two draw choices out at fixed offsets.
fn draw_choice(
    ui: &mut Ui,
    rect: Rect,
    top_offset: f32,
    label: &str,
    selected: bool,
    salt: &'static str,
) -> bool {
    let row = Rect::from_min_size(
        Pos2::new(rect.left() + 24.0, rect.top() + top_offset),
        Vec2::new(220.0, 18.0),
    );
    radio(ui, row, label, selected, salt)
}

/// A radio row; returns `true` when clicked.
fn radio(ui: &mut Ui, row: Rect, label: &str, selected: bool, salt: &'static str) -> bool {
    let response = ui.interact(row, Id::new(("sol-radio", salt)), Sense::click());
    let center = Pos2::new(row.left() + 7.0, row.center().y);
    ui.painter()
        .circle_stroke(center, 6.0, Stroke::new(1.0, Color32::BLACK));
    if selected {
        ui.painter().circle_filled(center, 2.5, Color32::BLACK);
    }
    ui.painter().text(
        Pos2::new(center.x + 12.0, row.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.0),
        Color32::BLACK,
    );
    response.clicked()
}

/// A checkbox row; returns `true` when clicked.
fn checkbox(ui: &mut Ui, row: Rect, label: &str, checked: bool, salt: &'static str) -> bool {
    let response = ui.interact(row, Id::new(("sol-check", salt)), Sense::click());
    let box_rect = Rect::from_center_size(
        Pos2::new(row.left() + 7.0, row.center().y),
        Vec2::splat(13.0),
    );
    draw_checkbox_face(ui.painter(), box_rect, checked);
    ui.painter().text(
        Pos2::new(box_rect.right() + 6.0, row.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.0),
        Color32::BLACK,
    );
    response.clicked()
}

/// The 13×13 white box, its blue border, and the green tick when set.
fn draw_checkbox_face(painter: &egui::Painter, box_rect: Rect, checked: bool) {
    painter.rect_filled(box_rect, 0.0, Color32::WHITE);
    painter.rect_stroke(
        box_rect,
        0.0,
        Stroke::new(1.0, theme::rgb(0x7f9db9)),
        StrokeKind::Inside,
    );
    if !checked {
        return;
    }
    let tick = Stroke::new(2.0, theme::rgb(0x006600));
    let elbow = Pos2::new(box_rect.center().x - 0.5, box_rect.bottom() - 3.5);
    painter.line_segment(
        [Pos2::new(box_rect.left() + 3.0, box_rect.center().y), elbow],
        tick,
    );
    painter.line_segment(
        [
            elbow,
            Pos2::new(box_rect.right() - 3.0, box_rect.top() + 3.0),
        ],
        tick,
    );
}

/// Seeds the shuffle from the clock (no external RNG crate is available).
fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15)
        | 1
}
