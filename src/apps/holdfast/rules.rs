//! The rules of Holdfast: the map, the turn and the win condition.
//!
//! A turn is one [`Orders`] value, written before any die is rolled.
//! [`apply_turn`] validates it, rolls the dice it is given and reports what
//! happened. Orders that stop making sense part way through a turn are skipped
//! rather than refused, so a player can plan a whole campaign blind.

/// Number of territories on the map.
pub const TERRITORIES: usize = 24;
/// Most reinforcement entries in one turn's orders.
pub const MAX_PLACEMENTS: usize = 12;
/// Most assaults in one turn's orders.
pub const MAX_ASSAULTS: usize = 8;

/// Longest round limit: past it, the turns of both players overflow the turn
/// count and the game would never end.
pub const MAX_ROUND_LIMIT: u16 = u16::MAX / 2;

/// Territory names by id: `(rank - 1) * 6 + file`, so a1 is 0 and f4 is 23.
pub const NAMES: [&str; TERRITORIES] = [
    "a1", "b1", "c1", "d1", "e1", "f1", //
    "a2", "b2", "c2", "d2", "e2", "f2", //
    "a3", "b3", "c3", "d3", "e3", "f3", //
    "a4", "b4", "c4", "d4", "e4", "f4",
];

/// Every pair of neighbouring territories, lower id first. The walls a2-a3,
/// b2-b3, e2-e3 and f2-f3 are the missing vertical pairs.
pub const LINKS: [(u8, u8); 34] = [
    // West to east, rank by rank.
    (0, 1),
    (1, 2),
    (2, 3),
    (3, 4),
    (4, 5),
    (6, 7),
    (7, 8),
    (8, 9),
    (9, 10),
    (10, 11),
    (12, 13),
    (13, 14),
    (14, 15),
    (15, 16),
    (16, 17),
    (18, 19),
    (19, 20),
    (20, 21),
    (21, 22),
    (22, 23),
    // South to north.
    (0, 6),
    (1, 7),
    (2, 8),
    (3, 9),
    (4, 10),
    (5, 11),
    (8, 14),
    (9, 15),
    (12, 18),
    (13, 19),
    (14, 20),
    (15, 21),
    (16, 22),
    (17, 23),
];

/// Territories where the defender wins ties: b2, e2, b3 and e3.
pub const HIGHLANDS: [u8; 4] = [7, 10, 13, 16];

/// The Narrows: c2, d2, c3 and d3. Holding all four pays a bonus, and they start
/// neutral.
pub const NARROWS: [u8; 4] = [8, 9, 14, 15];

/// Neighbours of each territory as a bit set, built from [`LINKS`].
const ADJACENT: [u32; TERRITORIES] = {
    let mut table = [0u32; TERRITORIES];
    let mut i = 0;
    while i < LINKS.len() {
        let (a, b) = LINKS[i];
        table[a as usize] |= 1 << b;
        table[b as usize] |= 1 << a;
        i += 1;
    }
    table
};

/// The name of territory `id`, or `None` if there is no such territory.
pub fn territory_name(id: u8) -> Option<&'static str> {
    NAMES.get(usize::from(id)).copied()
}

/// The id of the territory spelled exactly `name`, such as `b3`.
pub fn parse_territory(name: &str) -> Option<u8> {
    NAMES.iter().position(|&n| n == name).map(|id| id as u8)
}

/// Whether the two territories are neighbours. Unknown ids are not.
pub fn linked(a: u8, b: u8) -> bool {
    usize::from(b) < TERRITORIES
        && ADJACENT
            .get(usize::from(a))
            .is_some_and(|set| set & (1 << b) != 0)
}

/// The neighbours of `id` in id order; none for an unknown id.
pub fn neighbours(id: u8) -> impl Iterator<Item = u8> {
    let set = ADJACENT.get(usize::from(id)).copied().unwrap_or(0);
    (0..TERRITORIES as u8).filter(move |&other| set & (1 << other) != 0)
}

/// Whether the defender of `id` wins ties.
pub fn is_highland(id: u8) -> bool {
    HIGHLANDS.contains(&id)
}

/// One of the two players.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Player {
    /// Starts holding files a to c, outside the Narrows.
    West,
    /// Starts holding files d to f, outside the Narrows.
    East,
}

impl Player {
    /// The opponent.
    pub fn other(self) -> Self {
        match self {
            Player::West => Player::East,
            Player::East => Player::West,
        }
    }
}

/// Who holds a territory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// Held by a player.
    Player(Player),
    /// Nobody's; its armies defend but never act.
    Neutral,
}

/// A target that drops as the game goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FallingTarget {
    /// The round (from 1) of the first drop.
    pub from_round: u16,
    /// Rounds between drops.
    pub every: u16,
    /// The target never drops below this.
    pub floor: u8,
}

/// Every number the balance depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Params {
    /// Most armies a territory holds.
    pub army_cap: u8,
    /// Armies on each territory a player starts with.
    pub start_armies: u8,
    /// Armies on each neutral territory at the start.
    pub neutral_armies: u8,
    /// Reinforcements are the territories held divided by this, rounded up.
    pub reinforce_divisor: u8,
    /// Fewest reinforcements before bonuses.
    pub reinforce_min: u8,
    /// Extra reinforcements for holding the Narrows.
    pub narrows_bonus: u8,
    /// Turns each player gets before the game is decided on holdings.
    pub round_limit: u16,
    /// Extra armies in the second mover's first reinforcement.
    pub second_mover_extra: u8,
    /// Territories that win the game.
    pub target: u8,
    /// Lowers the target in later rounds.
    pub falling_target: Option<FallingTarget>,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            army_cap: 15,
            start_armies: 3,
            neutral_armies: 4,
            reinforce_divisor: 3,
            reinforce_min: 2,
            narrows_bonus: 3,
            round_limit: 20,
            second_mover_extra: 2,
            target: 16,
            // 16 up to round 11, 15 in rounds 12 and 13, 14 from then on.
            falling_target: Some(FallingTarget {
                from_round: 12,
                every: 2,
                floor: 14,
            }),
        }
    }
}

/// Why a [`Params`] value can't start a game.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ParamsError {
    /// Starting and neutral armies must be between 1 and the army cap.
    #[error("starting and neutral armies must be from 1 to the army cap")]
    Armies,
    /// The reinforcement divisor is zero.
    #[error("the reinforcement divisor must be at least 1")]
    Divisor,
    /// The round limit is zero or over [`MAX_ROUND_LIMIT`].
    #[error("the round limit must be from 1 to {MAX_ROUND_LIMIT}")]
    RoundLimit,
    /// The target is not a possible number of territories.
    #[error("the target must be from 1 to 24 territories")]
    Target,
    /// The falling target never steps, or has an impossible floor.
    #[error("a falling target needs a step of at least 1 round and a floor from 1 to the target")]
    FallingTarget,
}

impl Params {
    /// Whether these numbers describe a playable game.
    pub fn check(&self) -> Result<(), ParamsError> {
        let armies = 1..=self.army_cap;
        if !armies.contains(&self.start_armies) || !armies.contains(&self.neutral_armies) {
            return Err(ParamsError::Armies);
        }
        if self.reinforce_divisor == 0 {
            return Err(ParamsError::Divisor);
        }
        if !(1..=MAX_ROUND_LIMIT).contains(&self.round_limit) {
            return Err(ParamsError::RoundLimit);
        }
        if self.target == 0 || usize::from(self.target) > TERRITORIES {
            return Err(ParamsError::Target);
        }
        if self
            .falling_target
            .is_some_and(|f| f.every == 0 || f.floor == 0 || f.floor > self.target)
        {
            return Err(ParamsError::FallingTarget);
        }
        Ok(())
    }

    /// Territories needed to win on a turn of `round`, counted from 1.
    pub fn target_for_round(&self, round: u16) -> u8 {
        let Some(fall) = self.falling_target else {
            return self.target;
        };
        if round < fall.from_round {
            return self.target;
        }
        let drops = (round - fall.from_round) / fall.every.max(1);
        let drops = u8::try_from(drops).unwrap_or(u8::MAX).saturating_add(1);
        self.target
            .saturating_sub(drops)
            .max(fall.floor.min(self.target))
    }
}

/// The whole position. Both players see all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    /// The numbers this game is played with.
    pub params: Params,
    /// Holder of each territory, by id.
    pub owner: [Owner; TERRITORIES],
    /// Armies on each territory, by id.
    pub armies: [u8; TERRITORIES],
    /// Turns resolved so far.
    pub turn: u16,
    /// Who writes the next orders.
    pub to_move: Player,
}

impl State {
    /// The opening position, with `first` to move.
    pub fn new(params: Params, first: Player) -> Result<Self, ParamsError> {
        params.check()?;
        let mut owner = [Owner::Neutral; TERRITORIES];
        let mut armies = [params.neutral_armies; TERRITORIES];
        for id in (0..TERRITORIES as u8).filter(|id| !NARROWS.contains(id)) {
            let player = if id % 6 < 3 {
                Player::West
            } else {
                Player::East
            };
            owner[usize::from(id)] = Owner::Player(player);
            armies[usize::from(id)] = params.start_armies;
        }
        Ok(Self {
            params,
            owner,
            armies,
            turn: 0,
            to_move: first,
        })
    }

    /// The round of the next turn, counted from 1.
    pub fn round(&self) -> u16 {
        self.turn / 2 + 1
    }

    /// Whether `player` holds territory `id`. Unknown ids are held by nobody.
    pub fn holds(&self, player: Player, id: u8) -> bool {
        self.owner.get(usize::from(id)) == Some(&Owner::Player(player))
    }

    /// How many territories `player` holds.
    pub fn territories(&self, player: Player) -> u8 {
        self.owner
            .iter()
            .filter(|&&o| o == Owner::Player(player))
            .count() as u8
    }

    /// How many armies `player` has on the board.
    pub fn total_armies(&self, player: Player) -> u32 {
        self.owner
            .iter()
            .zip(&self.armies)
            .filter(|&(&o, _)| o == Owner::Player(player))
            .map(|(_, &n)| u32::from(n))
            .sum()
    }

    /// The set of territories `player` holds, one bit per id.
    fn held_set(&self, player: Player) -> u32 {
        (0..TERRITORIES as u8)
            .filter(|&id| self.holds(player, id))
            .fold(0, |set, id| set | 1 << id)
    }

    /// Whether a path of `player`'s own territories joins `from` and `to`.
    pub fn connected(&self, player: Player, from: u8, to: u8) -> bool {
        if !self.holds(player, from) || !self.holds(player, to) {
            return false;
        }
        let held = self.held_set(player);
        let mut reached = 1u32 << from;
        loop {
            let next = ADJACENT
                .iter()
                .enumerate()
                .filter(|&(id, _)| reached & (1 << id) != 0)
                .fold(reached, |set, (_, adjacent)| set | (adjacent & held));
            if next == reached {
                return reached & (1 << to) != 0;
            }
            reached = next;
        }
    }
}

/// Armies `player` places on their turn: the income for what they hold, cut to
/// what their territories have room for.
pub fn allowance(state: &State, player: Player) -> u8 {
    let params = &state.params;
    let held = state.territories(player);
    let mut income = u32::from(
        held.div_ceil(params.reinforce_divisor.max(1))
            .max(params.reinforce_min),
    );
    if NARROWS.iter().all(|&id| state.holds(player, id)) {
        income += u32::from(params.narrows_bonus);
    }
    // The second mover has not reinforced yet on turn 0, or is about to on turn 1.
    if (state.turn == 0 && player != state.to_move) || (state.turn == 1 && player == state.to_move)
    {
        income += u32::from(params.second_mover_extra);
    }

    // Orders can name only so many territories, so only the roomiest count.
    let mut room = [0u8; TERRITORIES];
    for (id, free) in room.iter_mut().enumerate() {
        if state.holds(player, id as u8) {
            *free = params.army_cap.saturating_sub(state.armies[id]);
        }
    }
    room.sort_unstable_by(|a, b| b.cmp(a));
    let room: u32 = room[..MAX_PLACEMENTS].iter().map(|&n| u32::from(n)).sum();

    u8::try_from(income.min(room)).unwrap_or(u8::MAX)
}

/// Armies to add to one territory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    /// Where to add them.
    pub territory: u8,
    /// How many.
    pub armies: u8,
}

/// An attack on a neighbouring territory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Assault {
    /// The territory the armies march out of.
    pub from: u8,
    /// The territory attacked.
    pub to: u8,
    /// Armies to send, clipped so that one stays behind.
    pub force: u8,
    /// Retreat once this many attackers or fewer are left.
    pub stop: u8,
}

/// A move of armies between two territories joined by the mover's own land.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Redeploy {
    /// Where the armies leave.
    pub from: u8,
    /// Where they arrive.
    pub to: u8,
    /// How many to move, clipped to what can leave and what fits.
    pub count: u8,
}

/// Everything a player decides in one turn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Orders {
    /// Reinforcements, which must add up to the [`allowance`].
    pub reinforce: Vec<Placement>,
    /// Attacks, resolved in this order.
    pub assaults: Vec<Assault>,
    /// The one move made after the attacks.
    pub redeploy: Option<Redeploy>,
}

/// Why a turn's orders are refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OrderError {
    /// The game has already been decided.
    #[error("the game is over")]
    GameOver,
    /// More placements than [`MAX_PLACEMENTS`].
    #[error("too many reinforcement entries")]
    TooManyPlacements,
    /// More assaults than [`MAX_ASSAULTS`].
    #[error("too many assaults")]
    TooManyAssaults,
    /// A territory id that is not on the map.
    #[error("there is no territory {0}")]
    UnknownTerritory(u8),
    /// Reinforcing a territory the mover doesn't hold.
    #[error("territory {0} is not yours to reinforce")]
    NotYours(u8),
    /// A placement of no armies.
    #[error("a reinforcement entry places no armies")]
    EmptyPlacement,
    /// The same territory reinforced twice.
    #[error("territory {0} is reinforced twice")]
    DuplicatePlacement(u8),
    /// A placement that would overfill a territory.
    #[error("territory {0} has no room for that many armies")]
    OverCap(u8),
    /// Placements that don't add up to the allowance.
    #[error("you must place {expected} armies, not {placed}")]
    Allowance {
        /// The mover's allowance.
        expected: u8,
        /// The sum of the placements.
        placed: u32,
    },
    /// An assault between territories that are not neighbours.
    #[error("territories {0} and {1} are not neighbours")]
    NotLinked(u8, u8),
    /// A force of zero, or more than a territory holds.
    #[error("an assault force of {0} is out of range")]
    Force(u8),
    /// A retreat line that would end the assault before it starts.
    #[error("the retreat line must be below the force sent")]
    Stop,
    /// A redeploy of no armies, or from a territory to itself.
    #[error("a redeploy needs at least one army and two different territories")]
    Redeploy,
}

fn index(id: u8) -> Result<usize, OrderError> {
    let index = usize::from(id);
    if index < TERRITORIES {
        Ok(index)
    } else {
        Err(OrderError::UnknownTerritory(id))
    }
}

/// Check everything that can be judged before any die is rolled. Whether an
/// assault or redeploy still holds is only known when it is resolved.
pub fn check_orders(state: &State, orders: &Orders) -> Result<(), OrderError> {
    if outcome(state) != Outcome::Ongoing {
        return Err(OrderError::GameOver);
    }
    if orders.reinforce.len() > MAX_PLACEMENTS {
        return Err(OrderError::TooManyPlacements);
    }
    if orders.assaults.len() > MAX_ASSAULTS {
        return Err(OrderError::TooManyAssaults);
    }

    let cap = state.params.army_cap;
    let mut seen = 0u32;
    let mut placed = 0u32;
    for &Placement { territory, armies } in &orders.reinforce {
        let id = index(territory)?;
        if !state.holds(state.to_move, territory) {
            return Err(OrderError::NotYours(territory));
        }
        if armies == 0 {
            return Err(OrderError::EmptyPlacement);
        }
        if seen & (1 << id) != 0 {
            return Err(OrderError::DuplicatePlacement(territory));
        }
        seen |= 1 << id;
        if armies > cap.saturating_sub(state.armies[id]) {
            return Err(OrderError::OverCap(territory));
        }
        placed += u32::from(armies);
    }
    let expected = allowance(state, state.to_move);
    if placed != u32::from(expected) {
        return Err(OrderError::Allowance { expected, placed });
    }

    for assault in &orders.assaults {
        index(assault.from)?;
        index(assault.to)?;
        if !linked(assault.from, assault.to) {
            return Err(OrderError::NotLinked(assault.from, assault.to));
        }
        if assault.force == 0 || assault.force > cap {
            return Err(OrderError::Force(assault.force));
        }
        if assault.stop >= assault.force {
            return Err(OrderError::Stop);
        }
    }

    if let Some(redeploy) = orders.redeploy {
        index(redeploy.from)?;
        index(redeploy.to)?;
        if redeploy.count == 0 || redeploy.from == redeploy.to {
            return Err(OrderError::Redeploy);
        }
    }
    Ok(())
}

/// One round of a clash: the armies left after the attacker rolls `attack` and
/// the defender rolls `defence`.
fn clash_round(attackers: u8, defenders: u8, highland: bool, attack: u8, defence: u8) -> (u8, u8) {
    if attack > defence {
        (attackers, defenders.saturating_sub(1))
    } else if attack < defence || highland || defenders <= 1 {
        // A tie goes to the defender on Highlands, and never takes the last one.
        (attackers.saturating_sub(1), defenders)
    } else {
        (attackers.saturating_sub(1), defenders - 1)
    }
}

/// Fight until the defenders are gone or no more than `stop` attackers are
/// left, and return the attackers and defenders still standing.
///
/// `dice` yields d6 values, the attacker's first in each round. Every round
/// costs at least one army, so the fight ends whatever the dice yield.
pub fn clash(
    mut attackers: u8,
    mut defenders: u8,
    stop: u8,
    highland: bool,
    mut dice: impl FnMut() -> u8,
) -> (u8, u8) {
    while defenders > 0 && attackers > stop {
        let attack = dice();
        let defence = dice();
        (attackers, defenders) = clash_round(attackers, defenders, highland, attack, defence);
    }
    (attackers, defenders)
}

/// What one assault order did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssaultResult {
    /// Its conditions no longer held, so no die was rolled.
    Skipped,
    /// The clash was fought.
    Fought {
        /// Armies actually sent, after clipping.
        force: u8,
        /// Attacking armies lost.
        attacker_losses: u8,
        /// Defending armies lost.
        defender_losses: u8,
        /// Whether the survivors took the territory.
        captured: bool,
    },
}

/// What a resolved turn did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnReport {
    /// Who moved.
    pub player: Player,
    /// Armies added.
    pub reinforced: u8,
    /// One result for each assault order, in order.
    pub assaults: Vec<AssaultResult>,
    /// Armies the redeploy moved: 0 if it was skipped or there was none.
    pub redeployed: u8,
    /// Where the game stands after the turn.
    pub outcome: Outcome,
}

/// Validate the mover's orders, resolve them with `dice` (a source of d6
/// values) and pass the turn. `state` is unchanged if the orders are refused.
pub fn apply_turn(
    state: &mut State,
    orders: &Orders,
    mut dice: impl FnMut() -> u8,
) -> Result<TurnReport, OrderError> {
    check_orders(state, orders)?;
    let player = state.to_move;
    let cap = state.params.army_cap;
    let reinforced = allowance(state, player);

    for placement in &orders.reinforce {
        let armies = &mut state.armies[usize::from(placement.territory)];
        *armies = armies.saturating_add(placement.armies);
    }

    let assaults = orders
        .assaults
        .iter()
        .map(|assault| resolve_assault(state, player, assault, &mut dice))
        .collect();

    let mut redeployed = 0;
    if let Some(Redeploy { from, to, count }) = orders.redeploy {
        if state.connected(player, from, to) {
            let (from, to) = (usize::from(from), usize::from(to));
            redeployed = count
                .min(state.armies[from].saturating_sub(1))
                .min(cap.saturating_sub(state.armies[to]));
            state.armies[from] -= redeployed;
            state.armies[to] += redeployed;
        }
    }

    state.turn = state.turn.saturating_add(1);
    state.to_move = player.other();
    Ok(TurnReport {
        player,
        reinforced,
        assaults,
        redeployed,
        outcome: outcome(state),
    })
}

/// Resolve an assault already passed by [`check_orders`].
fn resolve_assault(
    state: &mut State,
    player: Player,
    assault: &Assault,
    dice: impl FnMut() -> u8,
) -> AssaultResult {
    let (from, to) = (usize::from(assault.from), usize::from(assault.to));
    if !state.holds(player, assault.from) || state.holds(player, assault.to) {
        return AssaultResult::Skipped;
    }
    let force = assault.force.min(state.armies[from].saturating_sub(1));
    if force <= assault.stop {
        return AssaultResult::Skipped;
    }
    let defending = state.armies[to];
    let (attackers, defenders) = clash(
        force,
        defending,
        assault.stop,
        is_highland(assault.to),
        dice,
    );
    let captured = defenders == 0;
    if captured {
        state.armies[from] -= force;
        state.armies[to] = attackers;
        state.owner[to] = Owner::Player(player);
    } else {
        state.armies[from] -= force - attackers;
        state.armies[to] = defenders;
    }
    AssaultResult::Fought {
        force,
        attacker_losses: force - attackers,
        defender_losses: defending - defenders,
        captured,
    }
}

/// Where the game stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Still being played.
    Ongoing,
    /// Won by a player.
    Win(Player),
    /// Level at the round limit.
    Draw,
}

/// Judge the position as it stands after the last resolved turn.
pub fn outcome(state: &State) -> Outcome {
    let Some(last) = state.turn.checked_sub(1) else {
        return Outcome::Ongoing;
    };
    let mover = state.to_move.other();
    let other = state.to_move;
    let target = state.params.target_for_round(last / 2 + 1);
    if state.territories(mover) >= target || state.territories(other) == 0 {
        return Outcome::Win(mover);
    }
    if u32::from(state.turn) < 2 * u32::from(state.params.round_limit) {
        return Outcome::Ongoing;
    }
    let holdings = |p| (state.territories(p), state.total_armies(p));
    match holdings(mover).cmp(&holdings(other)) {
        std::cmp::Ordering::Greater => Outcome::Win(mover),
        std::cmp::Ordering::Less => Outcome::Win(other),
        std::cmp::Ordering::Equal => Outcome::Draw,
    }
}

#[cfg(test)]
mod tests {
    use rand::rngs::StdRng;
    use rand::{Rng, SeedableRng};

    use super::*;
    use Player::{East, West};

    fn t(name: &str) -> u8 {
        parse_territory(name).expect("a territory name")
    }

    fn start() -> State {
        State::new(Params::default(), West).expect("default params")
    }

    /// Dice that yield `rolls` and no more.
    fn rolls(rolls: &[u8]) -> impl FnMut() -> u8 + '_ {
        let mut rolls = rolls.iter();
        move || *rolls.next().expect("more dice were rolled than expected")
    }

    fn set(state: &mut State, name: &str, owner: Owner, armies: u8) {
        let id = usize::from(t(name));
        state.owner[id] = owner;
        state.armies[id] = armies;
    }

    fn place(name: &str, armies: u8) -> Placement {
        Placement {
            territory: t(name),
            armies,
        }
    }

    fn assault(from: &str, to: &str, force: u8, stop: u8) -> Assault {
        Assault {
            from: t(from),
            to: t(to),
            force,
            stop,
        }
    }

    /// Orders that place the whole allowance on a1 and make the given attacks.
    fn orders(state: &State, assaults: &[Assault]) -> Orders {
        Orders {
            reinforce: vec![place("a1", allowance(state, state.to_move))],
            assaults: assaults.to_vec(),
            redeploy: None,
        }
    }

    fn fought(result: AssaultResult) -> (u8, u8, u8, bool) {
        match result {
            AssaultResult::Fought {
                force,
                attacker_losses,
                defender_losses,
                captured,
            } => (force, attacker_losses, defender_losses, captured),
            AssaultResult::Skipped => panic!("the assault was skipped"),
        }
    }

    #[test]
    fn map_has_34_links_and_is_mirrored() {
        assert_eq!(LINKS.len(), 34);
        let mirror = |id: u8| id / 6 * 6 + (5 - id % 6);
        for (i, &(a, b)) in LINKS.iter().enumerate() {
            assert!(a < b && !LINKS[..i].contains(&(a, b)));
            assert!(b - a == 6 || (b - a == 1 && a / 6 == b / 6), "{a}-{b}");
            assert!(linked(a, b) && linked(b, a) && linked(mirror(a), mirror(b)));
        }
        for (a, b) in [("a2", "a3"), ("b2", "b3"), ("e2", "e3"), ("f2", "f3")] {
            assert!(!linked(t(a), t(b)));
        }
        for id in 0..TERRITORIES as u8 {
            assert_eq!(is_highland(id), is_highland(mirror(id)));
            assert_eq!(NARROWS.contains(&id), NARROWS.contains(&mirror(id)));
        }
        let state = start();
        for id in 0..TERRITORIES as u8 {
            let expected = match state.owner[usize::from(id)] {
                Owner::Player(p) => Owner::Player(p.other()),
                Owner::Neutral => Owner::Neutral,
            };
            assert_eq!(state.owner[usize::from(mirror(id))], expected);
        }
        assert_eq!(state.territories(West), 10);
        assert_eq!(state.total_armies(East), 30);
        for name in ["c2", "d2", "c3", "d3"] {
            assert!(NARROWS.contains(&t(name)));
            assert_eq!(state.owner[usize::from(t(name))], Owner::Neutral);
        }
    }

    #[test]
    fn names_parse_strictly() {
        for id in 0..TERRITORIES as u8 {
            let name = territory_name(id).expect("on the map");
            assert_eq!(parse_territory(name), Some(id));
            assert_eq!(name.as_bytes()[0], b'a' + id % 6);
            assert_eq!(name.as_bytes()[1], b'1' + id / 6);
        }
        assert_eq!(territory_name(24), None);
        for bad in [
            "", "a", "a0", "a5", "g1", "A1", "a01", "a1 ", " a1", "é1", "a€",
        ] {
            assert_eq!(parse_territory(bad), None, "{bad:?}");
        }
        assert!(!linked(24, 0) && !linked(0, 200));
        assert_eq!(neighbours(200).count(), 0);
    }

    #[test]
    fn params_are_checked() {
        assert_eq!(Params::default().check(), Ok(()));
        let base = Params::default;
        let fall = |every, floor| {
            Some(FallingTarget {
                from_round: 1,
                every,
                floor,
            })
        };
        #[rustfmt::skip]
        let bad = [
            (Params { start_armies: 0, ..base() }, ParamsError::Armies),
            (Params { neutral_armies: 16, ..base() }, ParamsError::Armies),
            (Params { reinforce_divisor: 0, ..base() }, ParamsError::Divisor),
            (Params { round_limit: 0, ..base() }, ParamsError::RoundLimit),
            (Params { target: 0, ..base() }, ParamsError::Target),
            (Params { target: 25, ..base() }, ParamsError::Target),
            (Params { falling_target: fall(0, 12), ..base() }, ParamsError::FallingTarget),
            (Params { falling_target: fall(1, 0), ..base() }, ParamsError::FallingTarget),
            (Params { falling_target: fall(1, 17), ..base() }, ParamsError::FallingTarget),
        ];
        for (params, error) in bad {
            assert_eq!(State::new(params, West), Err(error), "{params:?}");
        }
    }

    #[test]
    fn the_longest_round_limit_still_ends() {
        let limit = |round_limit| Params {
            round_limit,
            ..Params::default()
        };
        for too_long in [MAX_ROUND_LIMIT + 1, u16::MAX] {
            assert_eq!(limit(too_long).check(), Err(ParamsError::RoundLimit));
        }
        let fixed = Params {
            falling_target: None,
            ..limit(MAX_ROUND_LIMIT)
        };
        let mut state = State::new(fixed, West).expect("the longest limit");
        state.turn = 2 * MAX_ROUND_LIMIT - 1;
        state.to_move = East;
        assert_eq!(outcome(&state), Outcome::Ongoing);
        let o = Orders {
            reinforce: vec![place("f1", allowance(&state, East))],
            ..Orders::default()
        };
        let report = apply_turn(&mut state, &o, rolls(&[])).expect("legal");
        assert_ne!(report.outcome, Outcome::Ongoing);
    }

    #[test]
    fn default_target_falls_late_in_the_game() {
        let params = Params::default();
        for (round, target) in [(1, 16), (11, 16), (12, 15), (13, 15), (14, 14), (20, 14)] {
            assert_eq!(params.target_for_round(round), target, "round {round}");
        }
    }

    #[test]
    fn first_allowances_favour_the_second_mover() {
        for first in [West, East] {
            let mut state = State::new(Params::default(), first).expect("default params");
            assert_eq!(allowance(&state, first), 4);
            assert_eq!(allowance(&state, first.other()), 6);
            let home = if first == West { "a1" } else { "f1" };
            let opening = Orders {
                reinforce: vec![place(home, 4)],
                ..Orders::default()
            };
            apply_turn(&mut state, &opening, rolls(&[])).expect("legal");
            assert_eq!(allowance(&state, first.other()), 6);
        }
    }

    #[test]
    fn falling_target_drops_to_its_floor() {
        let fixed = Params {
            falling_target: None,
            ..Params::default()
        };
        assert_eq!(fixed.target_for_round(u16::MAX), 16);
        let params = Params {
            falling_target: Some(FallingTarget {
                from_round: 10,
                every: 3,
                floor: 13,
            }),
            ..Params::default()
        };
        for (round, target) in [
            (1, 16),
            (9, 16),
            (10, 15),
            (12, 15),
            (13, 14),
            (16, 13),
            (19, 13),
            (u16::MAX, 13),
        ] {
            assert_eq!(params.target_for_round(round), target, "round {round}");
        }
    }

    #[test]
    fn allowance_counts_territories_and_the_narrows() {
        let mut state = start();
        // Past both first turns, so the second mover's extra is spent.
        state.turn = 2;
        // 10 territories is 4.
        assert_eq!(allowance(&state, West), 4);
        for name in ["c2", "d2", "c3"] {
            set(&mut state, name, Owner::Player(West), 2);
        }
        // 13 territories is 5; three of the Narrows pay no bonus.
        assert_eq!(allowance(&state, West), 5);
        set(&mut state, "d3", Owner::Player(West), 2);
        // 14 territories is still 5, and the Narrows add 3.
        assert_eq!(allowance(&state, West), 8);
        set(&mut state, "c2", Owner::Neutral, 2);
        assert_eq!(allowance(&state, West), 5);

        let mut lone = start();
        for id in 0..TERRITORIES {
            lone.owner[id] = Owner::Neutral;
        }
        set(&mut lone, "a1", Owner::Player(West), 1);
        lone.turn = 2;
        assert_eq!(allowance(&lone, West), 2);
        assert_eq!(allowance(&lone, East), 0);
    }

    #[test]
    fn allowance_is_cut_to_the_room_left() {
        let mut state = start();
        for id in 0..TERRITORIES as u8 {
            if state.holds(West, id) {
                state.armies[usize::from(id)] = 15;
            }
        }
        assert_eq!(allowance(&state, West), 0);
        assert_eq!(check_orders(&state, &Orders::default()), Ok(()));
        set(&mut state, "b1", Owner::Player(West), 13);
        assert_eq!(allowance(&state, West), 2);
        let mut all = Orders {
            reinforce: vec![place("b1", 2)],
            ..Orders::default()
        };
        assert_eq!(check_orders(&state, &all), Ok(()));
        all.reinforce[0].armies = 3;
        assert_eq!(
            check_orders(&state, &all),
            Err(OrderError::OverCap(t("b1")))
        );

        // Only as many territories as orders can name count towards the room.
        let mut state = State::new(
            Params {
                army_cap: 4,
                reinforce_divisor: 1,
                reinforce_min: 40,
                ..Params::default()
            },
            West,
        )
        .expect("valid params");
        for id in 0..TERRITORIES {
            state.owner[id] = Owner::Player(West);
            state.armies[id] = 3;
        }
        assert_eq!(usize::from(allowance(&state, West)), MAX_PLACEMENTS);
    }

    #[test]
    fn second_mover_gets_the_extra_once() {
        let params = Params {
            second_mover_extra: 2,
            ..Params::default()
        };
        let mut state = State::new(params, East).expect("valid params");
        assert_eq!(allowance(&state, East), 4);
        assert_eq!(allowance(&state, West), 6);
        let first = Orders {
            reinforce: vec![place("f1", 4)],
            ..Orders::default()
        };
        apply_turn(&mut state, &first, rolls(&[])).expect("legal");
        assert_eq!(allowance(&state, West), 6);
        let second = orders(&state, &[]);
        let report = apply_turn(&mut state, &second, rolls(&[])).expect("legal");
        assert_eq!(report.reinforced, 6);
        assert_eq!(allowance(&state, West), 4);
        assert_eq!(allowance(&state, East), 4);
    }

    #[test]
    fn bad_orders_are_refused_and_change_nothing() {
        let state = start();
        let good = orders(&state, &[]);
        let with = |change: fn(&mut Orders)| {
            let mut orders = good.clone();
            change(&mut orders);
            orders
        };
        let assaulting = |from, to, force, stop| {
            let mut orders = good.clone();
            orders.assaults.push(Assault {
                from,
                to,
                force,
                stop,
            });
            orders
        };
        let redeploying = |from, to, count| {
            let mut orders = good.clone();
            orders.redeploy = Some(Redeploy { from, to, count });
            orders
        };
        let cases = [
            (
                with(|o| o.reinforce = vec![place("a1", 1); 13]),
                OrderError::TooManyPlacements,
            ),
            (
                with(|o| o.assaults = vec![assault("c1", "d1", 1, 0); 9]),
                OrderError::TooManyAssaults,
            ),
            (
                with(|o| o.reinforce[0].territory = 24),
                OrderError::UnknownTerritory(24),
            ),
            (
                with(|o| o.reinforce[0].territory = t("f1")),
                OrderError::NotYours(t("f1")),
            ),
            (
                with(|o| o.reinforce.push(place("b1", 0))),
                OrderError::EmptyPlacement,
            ),
            (
                with(|o| o.reinforce = vec![place("a1", 2), place("a1", 2)]),
                OrderError::DuplicatePlacement(t("a1")),
            ),
            (
                with(|o| o.reinforce[0].armies = 13),
                OrderError::OverCap(t("a1")),
            ),
            (
                with(|o| o.reinforce[0].armies = 3),
                OrderError::Allowance {
                    expected: 4,
                    placed: 3,
                },
            ),
            (
                with(|o| o.reinforce[0].armies = 5),
                OrderError::Allowance {
                    expected: 4,
                    placed: 5,
                },
            ),
            (
                assaulting(255, t("d1"), 1, 0),
                OrderError::UnknownTerritory(255),
            ),
            (
                assaulting(t("c1"), 99, 1, 0),
                OrderError::UnknownTerritory(99),
            ),
            (
                assaulting(t("a2"), t("a3"), 1, 0),
                OrderError::NotLinked(t("a2"), t("a3")),
            ),
            (assaulting(t("c1"), t("d1"), 0, 0), OrderError::Force(0)),
            (assaulting(t("c1"), t("d1"), 16, 0), OrderError::Force(16)),
            (assaulting(t("c1"), t("d1"), 3, 3), OrderError::Stop),
            (redeploying(24, 0, 1), OrderError::UnknownTerritory(24)),
            (redeploying(0, 24, 1), OrderError::UnknownTerritory(24)),
            (redeploying(0, 1, 0), OrderError::Redeploy),
            (redeploying(1, 1, 2), OrderError::Redeploy),
        ];
        for (orders, error) in cases {
            let mut after = state;
            assert_eq!(apply_turn(&mut after, &orders, rolls(&[])), Err(error));
            assert_eq!(after, state);
        }
    }

    #[test]
    fn force_is_clipped_and_a_capture_moves_the_survivors_in() {
        let mut state = start();
        set(&mut state, "c1", Owner::Player(West), 5);
        set(&mut state, "d1", Owner::Player(East), 2);
        let o = orders(&state, &[assault("c1", "d1", 15, 0)]);
        let report = apply_turn(&mut state, &o, rolls(&[6, 1, 6, 1])).expect("legal");
        assert_eq!(fought(report.assaults[0]), (4, 0, 2, true));
        assert_eq!(state.armies[usize::from(t("c1"))], 1);
        assert_eq!(state.armies[usize::from(t("d1"))], 4);
        assert!(state.holds(West, t("d1")));
        assert_eq!((state.turn, state.to_move), (1, East));
    }

    #[test]
    fn orders_that_no_longer_hold_are_skipped() {
        let mut state = start();
        set(&mut state, "c1", Owner::Player(West), 1);
        set(&mut state, "c4", Owner::Player(West), 4);
        set(&mut state, "d1", Owner::Player(East), 1);
        set(&mut state, "c3", Owner::Neutral, 2);
        let o = orders(
            &state,
            &[
                assault("c1", "d1", 5, 0),  // nobody can leave
                assault("c4", "d4", 15, 3), // clipped to the retreat line
                assault("d1", "e1", 1, 0),  // not the mover's
                assault("b1", "c1", 2, 0),  // already the mover's
                assault("c4", "c3", 3, 0),  // fought
                assault("b4", "c4", 1, 0),  // still the mover's
            ],
        );
        let report = apply_turn(&mut state, &o, rolls(&[6, 1, 6, 1])).expect("legal");
        use AssaultResult::Skipped;
        assert_eq!(report.assaults[..4], [Skipped; 4]);
        assert_eq!(fought(report.assaults[4]), (3, 0, 2, true));
        assert_eq!(report.assaults[5], Skipped);
    }

    /// A test vector for other implementations: one turn from the opening, with
    /// the default numbers and West to move.
    #[test]
    fn golden_turn_uses_the_dice_in_assault_order() {
        let mut state = start();
        let o = Orders {
            reinforce: vec![place("c1", 2), place("c4", 2)],
            assaults: vec![
                assault("c1", "d1", 4, 0), // takes d1
                assault("c1", "d1", 4, 0), // skipped: d1 is West's by now
                assault("c4", "d4", 4, 2), // retreats
            ],
            redeploy: None,
        };
        // Attacker's die first in each pair.
        #[rustfmt::skip]
        let dice = [
            6, 2,  3, 5,  4, 4,  5, 1, // c1 to d1
            2, 6,  5, 3,  1, 4,        // c4 to d4
        ];
        let mut unused = dice.iter();
        let report = apply_turn(&mut state, &o, || {
            *unused.next().expect("more dice were rolled than expected")
        })
        .expect("legal");
        assert_eq!(unused.next(), None, "not every die was rolled");

        assert_eq!(report.reinforced, 4);
        assert_eq!(
            report.assaults,
            [
                AssaultResult::Fought {
                    force: 4,
                    attacker_losses: 2,
                    defender_losses: 3,
                    captured: true,
                },
                AssaultResult::Skipped,
                AssaultResult::Fought {
                    force: 4,
                    attacker_losses: 2,
                    defender_losses: 1,
                    captured: false,
                },
            ]
        );
        assert_eq!(report.redeployed, 0);
        assert_eq!(report.outcome, Outcome::Ongoing);
        assert_eq!((state.turn, state.to_move), (1, East));

        // Rank 1 first, files a to f; a dot is neutral.
        let owners: String = state
            .owner
            .iter()
            .map(|owner| match owner {
                Owner::Player(West) => 'W',
                Owner::Player(East) => 'E',
                Owner::Neutral => '.',
            })
            .collect();
        assert_eq!(owners, "WWWWEEWW..EEWW..EEWWWEEE");
        #[rustfmt::skip]
        let armies = [
            3, 3, 1, 2, 3, 3,
            3, 3, 4, 4, 3, 3,
            3, 3, 4, 4, 3, 3,
            3, 3, 3, 2, 3, 3,
        ];
        assert_eq!(state.armies, armies);
    }

    #[test]
    fn attackers_retreat_at_the_stop_line() {
        let mut state = start();
        set(&mut state, "c1", Owner::Player(West), 6);
        let o = orders(&state, &[assault("c1", "d1", 5, 3)]);
        let report = apply_turn(&mut state, &o, rolls(&[1, 6, 1, 6])).expect("legal");
        assert_eq!(fought(report.assaults[0]), (5, 2, 0, false));
        assert_eq!(state.armies[usize::from(t("c1"))], 4);
        assert_eq!(state.armies[usize::from(t("d1"))], 3);
        assert!(state.holds(East, t("d1")));
    }

    #[test]
    fn ties_depend_on_the_ground_and_spare_the_last_defender() {
        // Plain ground: a tie costs both, but never takes the last defender.
        assert_eq!(clash_round(3, 2, false, 4, 4), (2, 1));
        assert_eq!(clash_round(3, 1, false, 4, 4), (2, 1));
        // Highlands: a tie only costs the attacker.
        assert_eq!(clash_round(3, 2, true, 4, 4), (2, 2));
        // The higher die wins either way, attacker's first.
        assert_eq!(clash(1, 1, 0, true, rolls(&[5, 4])), (1, 0));
        assert_eq!(clash(1, 1, 0, false, rolls(&[4, 5])), (0, 1));
        // Dice that only ever tie still end the fight.
        assert_eq!(clash(15, 15, 0, false, || 3), (0, 1));
        assert_eq!(clash(15, 15, 0, true, || 3), (0, 15));

        let mut state = start();
        set(&mut state, "c2", Owner::Player(East), 1);
        set(&mut state, "b2", Owner::Player(East), 2);
        set(&mut state, "a2", Owner::Player(West), 3);
        set(&mut state, "b1", Owner::Player(West), 3);
        let o = orders(&state, &[assault("a2", "b2", 2, 0)]);
        let report = apply_turn(&mut state, &o, rolls(&[2, 2, 2, 2])).expect("legal");
        assert_eq!(fought(report.assaults[0]), (2, 2, 0, false));
    }

    #[test]
    fn redeploy_needs_a_path_and_is_clipped() {
        let mut state = start();
        set(&mut state, "a1", Owner::Player(West), 9);
        set(&mut state, "a4", Owner::Player(West), 14);
        // a1 to a4 has no path: the walls are up and the Narrows are neutral.
        let mut o = Orders {
            reinforce: vec![place("b1", 4)],
            redeploy: Some(Redeploy {
                from: t("a1"),
                to: t("a4"),
                count: 8,
            }),
            ..Orders::default()
        };
        let mut cut = state;
        let report = apply_turn(&mut cut, &o, rolls(&[])).expect("legal");
        assert_eq!(report.redeployed, 0);

        set(&mut state, "c2", Owner::Player(West), 1);
        set(&mut state, "c3", Owner::Player(West), 1);
        let mut joined = state;
        let report = apply_turn(&mut joined, &o, rolls(&[])).expect("legal");
        // Only one fits on a4.
        assert_eq!(report.redeployed, 1);
        assert_eq!(joined.armies[usize::from(t("a4"))], 15);
        assert_eq!(joined.armies[usize::from(t("a1"))], 8);

        // One army always stays behind.
        o.redeploy = Some(Redeploy {
            from: t("a1"),
            to: t("c3"),
            count: 200,
        });
        let report = apply_turn(&mut state, &o, rolls(&[])).expect("legal");
        assert_eq!(report.redeployed, 8);
        assert_eq!(state.armies[usize::from(t("a1"))], 1);
    }

    #[test]
    fn redeploy_can_use_land_taken_this_turn_and_skips_enemy_ends() {
        let mut state = start();
        set(&mut state, "c1", Owner::Player(West), 3);
        set(&mut state, "d1", Owner::Neutral, 1);
        let mut o = orders(&state, &[assault("c1", "d1", 2, 0)]);
        o.redeploy = Some(Redeploy {
            from: t("a1"),
            to: t("d1"),
            count: 3,
        });
        let mut after = state;
        let report = apply_turn(&mut after, &o, rolls(&[6, 1])).expect("legal");
        assert_eq!(report.redeployed, 3);
        let mut failed = state;
        let report = apply_turn(&mut failed, &o, rolls(&[1, 6, 1, 6])).expect("legal");
        assert_eq!(report.redeployed, 0);
    }

    #[test]
    fn mover_wins_at_the_target_or_by_wiping_the_opponent_out() {
        let mut state = start();
        for name in ["c2", "d2", "c3", "d3", "d1"] {
            set(&mut state, name, Owner::Player(West), 1);
        }
        set(&mut state, "c1", Owner::Player(West), 3);
        set(&mut state, "d4", Owner::Neutral, 1);
        assert_eq!(state.territories(West), 15);
        set(&mut state, "e1", Owner::Neutral, 1);
        let o = orders(&state, &[assault("d1", "e1", 1, 0)]);
        let mut short = state;
        let report = apply_turn(&mut short, &o, rolls(&[])).expect("legal");
        assert_eq!(report.outcome, Outcome::Ongoing);

        set(&mut state, "d1", Owner::Player(West), 2);
        let report = apply_turn(&mut state, &o, rolls(&[6, 1])).expect("legal");
        assert_eq!(report.outcome, Outcome::Win(West));
        assert_eq!(
            check_orders(&state, &Orders::default()),
            Err(OrderError::GameOver)
        );

        let mut last = start();
        for id in 0..TERRITORIES {
            last.owner[id] = Owner::Neutral;
        }
        set(&mut last, "a1", Owner::Player(West), 3);
        set(&mut last, "b1", Owner::Player(East), 1);
        let o = orders(&last, &[assault("a1", "b1", 9, 0)]);
        let report = apply_turn(&mut last, &o, rolls(&[6, 1])).expect("legal");
        assert_eq!(report.outcome, Outcome::Win(West));
    }

    #[test]
    fn holding_the_target_only_wins_on_your_own_turn() {
        let mut state = start();
        for name in ["c1", "c2", "c3", "c4", "d2", "d3"] {
            set(&mut state, name, Owner::Player(East), 1);
        }
        assert_eq!(state.territories(East), 16);
        let o = orders(&state, &[]);
        let report = apply_turn(&mut state, &o, rolls(&[])).expect("legal");
        assert_eq!(report.outcome, Outcome::Ongoing);
    }

    #[test]
    fn a_falling_target_is_judged_by_the_round_just_played() {
        let mut state = start();
        state.params.falling_target = Some(FallingTarget {
            from_round: 2,
            every: 1,
            floor: 10,
        });
        state.turn = 1;
        assert_eq!(outcome(&state), Outcome::Ongoing);
        state.turn = 3;
        state.to_move = East;
        assert_eq!(state.territories(West), 10);
        // Round 2 asks for 15, round 7 for the floor of 10.
        assert_eq!(outcome(&state), Outcome::Ongoing);
        state.turn = 13;
        assert_eq!(outcome(&state), Outcome::Win(West));
        // East has just played round 6, which asks for 11. Round 7, about to
        // start, would already ask for the 10 East holds.
        state.turn = 12;
        state.to_move = West;
        assert_eq!(state.territories(East), 10);
        assert_eq!(outcome(&state), Outcome::Ongoing);
    }

    #[test]
    fn round_limit_goes_to_territories_then_armies() {
        let mut state = start();
        state.turn = 39;
        state.to_move = East;
        assert_eq!(outcome(&state), Outcome::Ongoing);
        state.turn = 40;
        state.to_move = West;
        assert_eq!(outcome(&state), Outcome::Draw);
        state.armies[usize::from(t("a1"))] += 1;
        assert_eq!(outcome(&state), Outcome::Win(West));
        set(&mut state, "c2", Owner::Player(East), 1);
        assert_eq!(outcome(&state), Outcome::Win(East));
    }

    /// Exact chance of taking the territory, walking every roll of the real round.
    fn odds(attackers: u8, defenders: u8, highland: bool) -> f64 {
        let mut chance = vec![vec![0.0; usize::from(defenders) + 1]; usize::from(attackers) + 1];
        for a in 0..=attackers {
            for d in 0..=defenders {
                chance[usize::from(a)][usize::from(d)] = if d == 0 {
                    1.0
                } else if a == 0 {
                    0.0
                } else {
                    let (mut sum, mut moves) = (0.0, 0);
                    for attack in 1..=6 {
                        for defence in 1..=6 {
                            let (na, nd) = clash_round(a, d, highland, attack, defence);
                            sum += chance[usize::from(na)][usize::from(nd)];
                            moves += 1;
                        }
                    }
                    sum / f64::from(moves)
                };
            }
        }
        chance[usize::from(attackers)][usize::from(defenders)]
    }

    #[test]
    fn clash_odds_are_as_published() {
        for (a, d, plain, highland) in [
            (3, 3, 42, 35),
            (5, 3, 73, 62),
            (8, 4, 87, 74),
            (4, 6, 18, 12),
            (14, 15, 37, 14),
        ] {
            assert_eq!((odds(a, d, false) * 100.0).round() as u32, plain, "{a}v{d}");
            assert_eq!(
                (odds(a, d, true) * 100.0).round() as u32,
                highland,
                "{a}v{d}"
            );
        }
        // The whole-clash loop agrees with the exact figure.
        let mut rng = StdRng::seed_from_u64(1);
        for highland in [false, true] {
            let trials = 100_000;
            let wins = (0..trials)
                .filter(|_| clash(5, 3, 0, highland, || rng.gen_range(1..=6)).1 == 0)
                .count();
            let sampled = wins as f64 / f64::from(trials);
            assert!((sampled - odds(5, 3, highland)).abs() < 0.01);
        }
    }

    /// Orders that `check_orders` must accept.
    fn legal_orders(state: &State, rng: &mut StdRng) -> Orders {
        let me = state.to_move;
        let cap = state.params.army_cap;
        let held: Vec<u8> = (0..TERRITORIES as u8)
            .filter(|&id| state.holds(me, id))
            .collect();
        let mut orders = Orders::default();

        // Fill the roomiest territories first when there is little room.
        let mut spots = held.clone();
        spots.sort_by_key(|&id| state.armies[usize::from(id)]);
        spots.truncate(MAX_PLACEMENTS);
        let mut added = [0u8; TERRITORIES];
        for _ in 0..allowance(state, me) {
            let open: Vec<u8> = spots
                .iter()
                .copied()
                .filter(|&id| state.armies[usize::from(id)] + added[usize::from(id)] < cap)
                .collect();
            added[usize::from(open[rng.gen_range(0..open.len())])] += 1;
        }
        orders.reinforce = (0..TERRITORIES as u8)
            .filter(|&id| added[usize::from(id)] > 0)
            .map(|id| Placement {
                territory: id,
                armies: added[usize::from(id)],
            })
            .collect();

        for _ in 0..rng.gen_range(0..=MAX_ASSAULTS) {
            let from = if held.is_empty() || rng.gen_bool(0.1) {
                rng.gen_range(0..24)
            } else {
                held[rng.gen_range(0..held.len())]
            };
            let next: Vec<u8> = neighbours(from).collect();
            let force = if rng.gen_bool(0.5) {
                cap
            } else {
                rng.gen_range(1..=cap)
            };
            orders.assaults.push(Assault {
                from,
                to: next[rng.gen_range(0..next.len())],
                force,
                stop: if rng.gen_bool(0.7) {
                    0
                } else {
                    rng.gen_range(0..force)
                },
            });
        }
        if rng.gen_bool(0.5) {
            let from = rng.gen_range(0..24);
            orders.redeploy = Some(Redeploy {
                from,
                to: (from + rng.gen_range(1..24)) % 24,
                count: rng.gen_range(1..=u8::MAX),
            });
        }
        orders
    }

    /// Arbitrary values, mostly near the valid range so later checks are reached.
    fn garbage(state: &State, rng: &mut StdRng) -> Orders {
        let byte = |rng: &mut StdRng| {
            if rng.gen_bool(0.8) {
                rng.gen_range(0..26)
            } else {
                rng.r#gen::<u8>()
            }
        };
        let mut orders = legal_orders(state, rng);
        for _ in 0..rng.gen_range(1..4) {
            match rng.gen_range(0..4) {
                0 => {
                    for _ in 0..rng.gen_range(1..20) {
                        orders.reinforce.push(Placement {
                            territory: byte(rng),
                            armies: byte(rng),
                        });
                    }
                }
                1 => {
                    if let Some(p) = orders.reinforce.first_mut() {
                        *p = Placement {
                            territory: byte(rng),
                            armies: byte(rng),
                        };
                    }
                }
                2 => {
                    for _ in 0..rng.gen_range(1..10) {
                        orders.assaults.push(Assault {
                            from: byte(rng),
                            to: byte(rng),
                            force: byte(rng),
                            stop: byte(rng),
                        });
                    }
                }
                _ => {
                    orders.redeploy = Some(Redeploy {
                        from: byte(rng),
                        to: byte(rng),
                        count: byte(rng),
                    });
                }
            }
        }
        orders
    }

    fn total(state: &State) -> i64 {
        state.armies.iter().map(|&n| i64::from(n)).sum()
    }

    #[test]
    fn random_games_keep_the_invariants() {
        let mut rng = StdRng::seed_from_u64(0x401d);
        for game in 0..3000 {
            let mut params = Params::default();
            if game % 3 == 0 {
                params.army_cap = rng.gen_range(1..=30);
                params.start_armies = rng.gen_range(1..=params.army_cap);
                params.neutral_armies = rng.gen_range(1..=params.army_cap);
                params.reinforce_divisor = rng.gen_range(1..=6);
                params.reinforce_min = rng.gen_range(0..=40);
                params.second_mover_extra = rng.gen_range(0..=3);
                params.target = rng.gen_range(11..=24);
                params.falling_target = rng.gen_bool(0.5).then(|| FallingTarget {
                    from_round: rng.gen_range(0..10),
                    every: rng.gen_range(1..5),
                    floor: rng.gen_range(1..=params.target),
                });
            }
            let first = if game % 2 == 0 { West } else { East };
            let mut state = State::new(params, first).expect("valid params");
            while outcome(&state) == Outcome::Ongoing {
                let before = state;
                if rng.gen_bool(0.3) {
                    let orders = garbage(&state, &mut rng);
                    let checked = check_orders(&state, &orders);
                    let mut scratch = state;
                    let applied = apply_turn(&mut scratch, &orders, || rng.gen_range(1..=6));
                    assert_eq!(applied.err(), checked.err());
                    if checked.is_err() {
                        assert_eq!(scratch, before);
                    }
                }
                let orders = legal_orders(&state, &mut rng);
                let report = apply_turn(&mut state, &orders, || rng.gen_range(1..=6))
                    .expect("legal orders are accepted");

                let mut lost = 0;
                let mut captured = 0u32;
                for (result, order) in report.assaults.iter().zip(&orders.assaults) {
                    if let AssaultResult::Fought {
                        attacker_losses,
                        defender_losses,
                        captured: taken,
                        ..
                    } = *result
                    {
                        lost += i64::from(attacker_losses) + i64::from(defender_losses);
                        if taken {
                            captured |= 1 << order.to;
                        }
                    }
                }
                assert_eq!(
                    total(&state),
                    total(&before) + i64::from(report.reinforced) - lost
                );
                for id in 0..TERRITORIES {
                    assert!((1..=params.army_cap).contains(&state.armies[id]));
                    let expected = if captured & (1 << id) != 0 {
                        Owner::Player(report.player)
                    } else {
                        before.owner[id]
                    };
                    assert_eq!(state.owner[id], expected);
                }
                assert_eq!(state.turn, before.turn + 1);
                assert_eq!(state.to_move, before.to_move.other());
                assert_eq!(report.outcome, outcome(&state));
            }
            assert!(state.turn <= 2 * params.round_limit);
        }
    }
}
