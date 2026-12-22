//! Balance simulator for Holdfast: plays bots against each other and prints one
//! line per pair. Every number in `Params` has a flag; see `--help`.
//!
//! Bots see the whole position but write their orders before any die is rolled,
//! as players do.

use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};

use lrgp::apps::holdfast::rules::*;

const USAGE: &str = "usage: holdfast_sim [options]
  --games N             games per pair (1000)
  --seed N              random seed (1)
  --pair A,B            one pair only; bots: random greedy cautious turtle planner
  --threads N           worker threads (4)
  --army-cap N          --start-armies N      --neutral-armies N
  --reinforce-divisor N --reinforce-min N     --narrows-bonus N
  --round-limit N       --second-extra N      --target N
  --fall-from R         first round with a lower target (12)
  --fall-every K        rounds between further drops (2)
  --fall-floor N        lowest target, at most --target (14)
  --no-fall             keep the target fixed, to see how often games stall

first% is the share of decided games won by whoever moved first.
drop% counts games won with fewer territories than --target, after it fell.";

/// SplitMix64: small, seedable and fast enough for rollouts.
#[derive(Clone)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (((self.next() >> 32) * n as u64) >> 32) as usize
    }

    fn die(&mut self) -> u8 {
        self.below(6) as u8 + 1
    }
}

fn ids() -> impl Iterator<Item = u8> {
    0..TERRITORIES as u8
}

/// Armies `player` could march against `id` with what is on the board.
fn pressure(state: &State, player: Player, id: u8) -> u32 {
    neighbours(id)
        .filter(|&n| state.holds(player, n))
        .map(|n| u32::from(state.armies[usize::from(n)].saturating_sub(1)))
        .sum()
}

fn is_border(state: &State, player: Player, id: u8) -> bool {
    neighbours(id).any(|n| !state.holds(player, n))
}

/// Reinforcement income ignoring the room left.
fn income(state: &State, player: Player) -> i32 {
    let p = &state.params;
    let held = state.territories(player);
    let mut total = i32::from(
        held.div_ceil(p.reinforce_divisor.max(1))
            .max(p.reinforce_min),
    );
    if NARROWS.iter().all(|&id| state.holds(player, id)) {
        total += i32::from(p.narrows_bonus);
    }
    total
}

/// Territories still needed to win on this turn or the next.
fn needed(state: &State, player: Player) -> i32 {
    let round = if player == state.to_move {
        state.round()
    } else {
        state.turn.saturating_add(1) / 2 + 1
    };
    i32::from(state.params.target_for_round(round)) - i32::from(state.territories(player))
}

/// Own turns left, this one included.
fn rounds_left(state: &State) -> i32 {
    i32::from(state.params.round_limit) - i32::from(state.round()) + 1
}

/// How much the mover wants territory `id`.
fn value(state: &State, id: u8) -> f32 {
    let me = state.to_move;
    let enemy = me.other();
    let mut value = 2.0;
    if state.holds(enemy, id) {
        value += 1.5;
        if needed(state, enemy) <= 2 {
            value += 2.0;
        }
    }
    if NARROWS.contains(&id) {
        let bonus = f32::from(state.params.narrows_bonus);
        let mine = NARROWS.iter().filter(|&&t| state.holds(me, t));
        // Closer to completing it is worth more; breaking theirs is worth the bonus.
        value += bonus * (mine.count() as f32 + 1.0) / NARROWS.len() as f32;
        if NARROWS.iter().all(|&t| state.holds(enemy, t)) {
            value += bonus;
        }
    }
    value
}

#[derive(Clone, Copy, PartialEq)]
enum Placing {
    /// Everything behind the most promising attack.
    Stack,
    /// Shared along the weakest borders.
    Spread,
}

/// The knobs of the rule-based player that all bots but `random` are built on.
#[derive(Clone, Copy)]
struct Style {
    /// Attack when the force is this many times the defenders.
    ratio: f32,
    /// The same, against the other player (turtles hold back here).
    enemy_ratio: f32,
    placing: Placing,
    /// Share of the enemy pressure left behind on a border that attacks.
    guard: f32,
    /// Go for this territory before any other.
    focus: Option<u8>,
    /// Whether to attack at all.
    attack: bool,
    /// Retreat once an attack is down to this share of the force sent.
    retreat: f32,
}

const GREEDY: Style = Style {
    ratio: 1.25,
    enemy_ratio: 1.25,
    placing: Placing::Stack,
    guard: 0.0,
    focus: None,
    attack: true,
    retreat: 0.0,
};

const CAUTIOUS: Style = Style {
    ratio: 2.0,
    enemy_ratio: 2.0,
    placing: Placing::Spread,
    ..GREEDY
};

const TURTLE: Style = Style {
    ratio: 1.5,
    enemy_ratio: 3.0,
    placing: Placing::Spread,
    ..GREEDY
};

impl Style {
    fn with_nerve(self, nerve: f32) -> Self {
        Style {
            ratio: self.ratio * nerve,
            enemy_ratio: self.enemy_ratio * nerve,
            ..self
        }
    }
}

/// Bend a style to the score: push when the target is in reach, and late on
/// when behind.
fn aware(state: &State, mut style: Style, turtle: bool) -> Style {
    let me = state.to_move;
    let behind = state.territories(me) <= state.territories(me.other());
    let last_rounds = rounds_left(state) <= 3;
    if needed(state, me) <= 2 || (last_rounds && behind) {
        style.ratio = style.ratio.min(1.1);
        style.enemy_ratio = style.enemy_ratio.min(1.1);
        style.guard = 0.0;
    } else if turtle && last_rounds {
        style.ratio = style.ratio.min(1.25);
        style.enemy_ratio = style.enemy_ratio.min(1.25);
    }
    style
}

fn required(state: &State, style: &Style, id: u8, defenders: u8) -> u32 {
    let ratio = if state.holds(state.to_move.other(), id) {
        style.enemy_ratio
    } else {
        style.ratio
    };
    let ground = if is_highland(id) { 1.3 } else { 1.0 };
    ((ratio * ground * f32::from(defenders)).ceil() as u32).max(1)
}

/// Armies being placed, kept within what the rules accept.
struct Draft<'a> {
    state: &'a State,
    added: [u8; TERRITORIES],
    left: u8,
    spots: usize,
}

impl<'a> Draft<'a> {
    fn new(state: &'a State) -> Self {
        Self {
            state,
            added: [0; TERRITORIES],
            left: allowance(state, state.to_move),
            spots: 0,
        }
    }

    fn strength(&self, id: u8) -> u8 {
        self.state.armies[usize::from(id)].saturating_add(self.added[usize::from(id)])
    }

    /// Put up to `count` armies on `id`, returning whether any fitted.
    fn add(&mut self, id: u8, count: u8) -> bool {
        let new = self.added[usize::from(id)] == 0;
        let room = self.state.params.army_cap.saturating_sub(self.strength(id));
        let count = count.min(room).min(self.left);
        if count == 0 || (new && self.spots == MAX_PLACEMENTS) {
            return false;
        }
        self.spots += usize::from(new);
        self.added[usize::from(id)] += count;
        self.left -= count;
        true
    }

    fn finish(mut self) -> (Vec<Placement>, [u8; TERRITORIES]) {
        if self.left > 0 {
            // The allowance is defined by the roomiest territories, so those
            // always take all of it.
            let mut roomy: Vec<u8> = ids()
                .filter(|&id| self.state.holds(self.state.to_move, id))
                .collect();
            roomy.sort_by_key(|&id| self.state.armies[usize::from(id)]);
            self = Draft::new(self.state);
            for id in roomy {
                self.add(id, u8::MAX);
            }
        }
        let placements = ids()
            .filter(|&id| self.added[usize::from(id)] > 0)
            .map(|id| Placement {
                territory: id,
                armies: self.added[usize::from(id)],
            })
            .collect();
        let mut armies = self.state.armies;
        for (armies, added) in armies.iter_mut().zip(self.added) {
            *armies = armies.saturating_add(added);
        }
        (placements, armies)
    }
}

/// Share the armies one at a time among the borders that need them most.
fn spread(draft: &mut Draft) {
    let state = draft.state;
    let me = state.to_move;
    let borders: Vec<(u8, i32)> = ids()
        .filter(|&id| state.holds(me, id) && is_border(state, me, id))
        .map(|id| {
            let enemy = pressure(state, me.other(), id) as i32;
            let neutral = neighbours(id).any(|n| state.owner[usize::from(n)] == Owner::Neutral);
            (id, enemy * 2 + i32::from(neutral))
        })
        .collect();
    while draft.left > 0 {
        let mut order: Vec<(u8, i32)> = borders
            .iter()
            .map(|&(id, threat)| (id, threat - 2 * i32::from(draft.strength(id))))
            .collect();
        order.sort_by_key(|&(_, need)| -need);
        if !order.iter().any(|&(id, _)| draft.add(id, 1)) {
            break;
        }
    }
}

/// Put everything next to the attack that looks best.
fn stack(draft: &mut Draft, style: &Style) {
    let state = draft.state;
    let me = state.to_move;
    let cap = state.params.army_cap;
    let score = |id: u8| {
        let force = pressure(state, me, id) + u32::from(draft.left);
        let need = required(state, style, id, state.armies[usize::from(id)]);
        let reach = (force as f32 / need as f32).min(1.0);
        value(state, id) * reach * reach / (need as f32).sqrt()
    };
    let best = style.focus.filter(|&id| !state.holds(me, id)).or_else(|| {
        ids()
            .filter(|&id| !state.holds(me, id))
            .filter(|&id| neighbours(id).any(|n| state.holds(me, n)))
            .map(|id| (id, score(id)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    });
    if let Some(target) = best {
        let mut sources: Vec<u8> = neighbours(target).filter(|&n| state.holds(me, n)).collect();
        sources.sort_by_key(|&id| cap.saturating_sub(state.armies[usize::from(id)]));
        sources.sort_by_key(|&id| u8::MAX - state.armies[usize::from(id)]);
        for id in sources {
            draft.add(id, u8::MAX);
        }
    }
    if draft.left > 0 {
        spread(draft);
    }
}

/// The orders of the rule-based player.
fn styled(state: &State, style: &Style) -> Orders {
    let me = state.to_move;
    let enemy = me.other();
    let mut draft = Draft::new(state);
    match style.placing {
        Placing::Stack => stack(&mut draft, style),
        Placing::Spread => spread(&mut draft),
    }
    let (reinforce, armies) = draft.finish();

    // Plan the attacks on a copy that assumes each one succeeds, so that later
    // orders can carry on from the land taken.
    let mut plan = *state;
    plan.armies = armies;
    let mut assaults = Vec::new();
    let mut spent = 0u32;
    let mut given_up = 0u32;
    while style.attack && assaults.len() < MAX_ASSAULTS {
        let spare = |plan: &State, id: u8| {
            let guard = (style.guard * pressure(plan, enemy, id) as f32) as u8;
            plan.armies[usize::from(id)]
                .saturating_sub(1)
                .saturating_sub(guard)
        };
        let mut best: Option<(u8, f32)> = None;
        for id in ids() {
            if plan.holds(me, id) || given_up & (1 << id) != 0 {
                continue;
            }
            let force: u32 = neighbours(id)
                .filter(|&n| plan.holds(me, n) && spent & (1 << n) == 0)
                .map(|n| u32::from(spare(&plan, n)))
                .sum();
            let need = required(&plan, style, id, plan.armies[usize::from(id)]);
            if force < need {
                continue;
            }
            let mut score = value(&plan, id) * (force as f32 / need as f32).min(2.0)
                / f32::from(plan.armies[usize::from(id)].max(1)).sqrt();
            if style.focus == Some(id) {
                score += 1000.0;
            }
            if best.is_none_or(|(_, s)| score > s) {
                best = Some((id, score));
            }
        }
        let Some((target, _)) = best else { break };

        let defenders = plan.armies[usize::from(target)];
        let need = required(&plan, style, target, defenders);
        let mut sources: Vec<(u8, u8)> = neighbours(target)
            .filter(|&n| plan.holds(me, n) && spent & (1 << n) == 0)
            .map(|n| (n, spare(&plan, n)))
            .filter(|&(_, force)| force > 0)
            .collect();
        sources.sort_by_key(|&(_, force)| u8::MAX - force);
        let mut sent = 0u32;
        for (from, force) in sources {
            if assaults.len() == MAX_ASSAULTS || sent >= need {
                break;
            }
            assaults.push(Assault {
                from,
                to: target,
                force,
                stop: (style.retreat * f32::from(force)) as u8,
            });
            spent |= 1 << from;
            sent += u32::from(force);
            plan.armies[usize::from(from)] -= force;
        }
        if sent == 0 {
            given_up |= 1 << target;
            continue;
        }
        plan.owner[usize::from(target)] = Owner::Player(me);
        let survivors = sent.saturating_sub(u32::from(defenders)).max(1);
        plan.armies[usize::from(target)] = survivors.min(u32::from(plan.params.army_cap)) as u8;
    }

    Orders {
        reinforce,
        redeploy: redeploy(state, &plan),
        assaults,
    }
}

/// Move the most idle armies to the weakest border they can reach.
fn redeploy(now: &State, plan: &State) -> Option<Redeploy> {
    let me = now.to_move;
    let need = |id: u8| {
        let armies = i32::from(plan.armies[usize::from(id)]);
        let enemy = pressure(plan, me.other(), id) as i32;
        let front = i32::from(is_border(plan, me, id));
        enemy + 2 * front - armies
    };
    let held = || ids().filter(|&id| now.holds(me, id));
    let spare = |id: u8| {
        let free = i32::from(plan.armies[usize::from(id)]) - 1;
        free.min(-need(id))
    };
    let from = held().max_by_key(|&id| spare(id))?;
    let count = u8::try_from(spare(from)).ok().filter(|&n| n > 0)?;
    let to = held()
        .filter(|&id| id != from && need(id) > need(from) && is_border(plan, me, id))
        .filter(|&id| now.connected(me, from, id))
        .max_by_key(|&id| need(id))?;
    Some(Redeploy { from, to, count })
}

fn random_orders(state: &State, rng: &mut Rng) -> Orders {
    let me = state.to_move;
    let held: Vec<u8> = ids().filter(|&id| state.holds(me, id)).collect();
    let mut draft = Draft::new(state);
    for _ in 0..200 {
        if draft.left == 0 || held.is_empty() {
            break;
        }
        draft.add(held[rng.below(held.len())], 1);
    }
    let (reinforce, armies) = draft.finish();

    let mut links: Vec<(u8, u8)> = held
        .iter()
        .filter(|&&from| armies[usize::from(from)] > 1)
        .flat_map(|&from| neighbours(from).map(move |to| (from, to)))
        .filter(|&(_, to)| !state.holds(me, to))
        .collect();
    let mut assaults = Vec::new();
    for _ in 0..rng.below(MAX_ASSAULTS + 1) {
        if links.is_empty() {
            break;
        }
        let (from, to) = links.swap_remove(rng.below(links.len()));
        let force = 1 + rng.below(usize::from(armies[usize::from(from)]) - 1) as u8;
        assaults.push(Assault {
            from,
            to,
            force,
            stop: rng.below(usize::from(force)) as u8,
        });
    }
    let redeploy = (held.len() > 1).then(|| {
        let from = rng.below(held.len());
        let to = (from + 1 + rng.below(held.len() - 1)) % held.len();
        Redeploy {
            from: held[from],
            to: held[to],
            count: 1 + rng.below(usize::from(state.params.army_cap)) as u8,
        }
    });
    Orders {
        reinforce,
        assaults,
        redeploy,
    }
}

/// How good the position is for `me` once their turn has been resolved.
fn evaluate(state: &State, me: Player) -> f32 {
    match outcome(state) {
        Outcome::Win(winner) => return if winner == me { 1000.0 } else { -1000.0 },
        Outcome::Draw => return 0.0,
        Outcome::Ongoing => {}
    }
    let enemy = me.other();
    // After the reply it is `me` to move, and their border is not yet at risk.
    let exposed = state.to_move == enemy;
    let mine = i32::from(state.territories(me));
    let theirs = i32::from(state.territories(enemy));
    let armies = state.total_armies(me) as f32 - state.total_armies(enemy) as f32;
    let mut score = 6.0 * (mine - theirs) as f32
        + 4.0 * (income(state, me) - income(state, enemy)) as f32
        + 3.0 * armies;

    // What the enemy could take next turn: the weakest of my border first,
    // out of the armies they have in reach of it.
    let mut pool = income(state, enemy) as f32
        + ids()
            .filter(|&id| state.holds(enemy, id) && is_border(state, enemy, id))
            .map(|id| f32::from(state.armies[usize::from(id)] - 1))
            .sum::<f32>();
    let mut open: Vec<(f32, f32)> = ids()
        .filter(|&id| state.holds(me, id))
        .filter_map(|id| {
            let near = pressure(state, enemy, id) as f32 + income(state, enemy) as f32;
            let touches = neighbours(id).any(|n| state.holds(enemy, n));
            let ground = if is_highland(id) { 1.3 } else { 1.0 };
            let cost = ground * f32::from(state.armies[usize::from(id)]);
            touches.then_some((cost, near))
        })
        .collect();
    open.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut losses = 0.0;
    for (cost, near) in open {
        let odds = ((near.min(pool) / cost - 0.7) / 1.3).clamp(0.0, 1.0);
        losses += odds;
        pool = (pool - odds * cost * 1.2).max(0.0);
    }
    if exposed {
        score -= 5.0 * losses;
    }

    // Being close to the target matters more than the count alone.
    let my_need = needed(state, me);
    let their_need = needed(state, enemy);
    score += 30.0 / (my_need.max(1) as f32);
    score -= 30.0 / (their_need.max(1) as f32);
    let reachable = ids()
        .filter(|&id| !state.holds(enemy, id))
        .filter(|&id| {
            let ground = if is_highland(id) { 1.3 } else { 1.0 };
            let force = pressure(state, enemy, id) as f32;
            force > ground * f32::from(state.armies[usize::from(id)])
        })
        .count() as i32;
    if exposed && reachable >= their_need {
        score -= 250.0;
    }
    // Near the round limit only the count of territories and armies matters.
    if rounds_left(state) <= 2 {
        score += 20.0 * (mine - theirs).signum() as f32;
    }
    score
}

/// Every order set the planner weighs up.
fn candidates(state: &State) -> Vec<Orders> {
    let me = state.to_move;
    let mut styles = Vec::new();
    for ratio in [0.9, 1.25, 1.6, 2.0, 2.8] {
        for placing in [Placing::Stack, Placing::Spread] {
            for guard in [0.0, 0.6] {
                styles.push(Style {
                    ratio,
                    enemy_ratio: ratio,
                    placing,
                    guard,
                    ..GREEDY
                });
            }
        }
    }
    let mut targets: Vec<(u8, f32)> = ids()
        .filter(|&id| !state.holds(me, id) && neighbours(id).any(|n| state.holds(me, n)))
        .map(|id| {
            let defenders = f32::from(state.armies[usize::from(id)].max(1));
            (id, value(state, id) / defenders)
        })
        .collect();
    targets.sort_by(|a, b| b.1.total_cmp(&a.1));
    for &(id, _) in targets.iter().take(4) {
        styles.push(Style {
            focus: Some(id),
            ..GREEDY
        });
    }
    for placing in [Placing::Stack, Placing::Spread] {
        styles.push(Style {
            placing,
            retreat: 0.4,
            ..GREEDY
        });
    }
    styles.push(TURTLE);
    styles.push(Style {
        attack: false,
        ..CAUTIOUS
    });

    let mut orders: Vec<Orders> = Vec::new();
    for style in &styles {
        let next = styled(state, style);
        if !orders.contains(&next) {
            orders.push(next);
        }
    }
    orders
}

/// Total score of `orders` over `rolls` dice rollouts. Every candidate meets the
/// same dice, which makes their differences much less noisy. With `reply`, the
/// opponent answers as a greedy player before the position is judged.
fn rollouts(
    state: &State,
    orders: &Orders,
    seed: u64,
    rolls: std::ops::Range<u64>,
    reply: bool,
) -> f32 {
    let me = state.to_move;
    rolls
        .map(|roll| {
            let mut rng = Rng(seed.wrapping_add(roll.wrapping_mul(0x2545_f491_4f6c_dd1d)));
            let mut next = *state;
            apply_turn(&mut next, orders, || rng.die()).expect("bots write legal orders");
            if reply && outcome(&next) == Outcome::Ongoing {
                let answer = styled(&next, &aware(&next, GREEDY, false));
                apply_turn(&mut next, &answer, || rng.die()).expect("bots write legal orders");
            }
            evaluate(&next, me)
        })
        .sum()
}

/// Screen every candidate with a few rollouts, then look harder at the best,
/// including what the opponent might do back.
fn planner(state: &State, rng: &mut Rng) -> Orders {
    const SCREEN: u64 = 12;
    const FINAL: u64 = 36;
    const REPLIES: u64 = 24;
    const KEPT: usize = 6;
    let seed = rng.next();
    let mut scored: Vec<(f32, Orders)> = candidates(state)
        .into_iter()
        .map(|orders| (rollouts(state, &orders, seed, 0..SCREEN, false), orders))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.truncate(KEPT);
    for (score, orders) in &mut scored {
        let now = *score + rollouts(state, orders, seed, SCREEN..FINAL, false);
        let later = rollouts(state, orders, seed, 0..REPLIES, true);
        *score = now / FINAL as f32 + later / REPLIES as f32;
    }
    scored
        .into_iter()
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, orders)| orders)
        .expect("there is always a candidate")
}

#[derive(Clone, Copy, PartialEq)]
enum Bot {
    Random,
    Greedy,
    Cautious,
    Turtle,
    Planner,
}

const BOTS: [(Bot, &str); 5] = [
    (Bot::Random, "random"),
    (Bot::Greedy, "greedy"),
    (Bot::Cautious, "cautious"),
    (Bot::Turtle, "turtle"),
    (Bot::Planner, "planner"),
];

impl Bot {
    fn name(self) -> &'static str {
        BOTS.iter()
            .find(|&&(bot, _)| bot == self)
            .map_or("?", |&(_, name)| name)
    }

    fn parse(name: &str) -> Result<Self, String> {
        BOTS.iter()
            .find(|&&(_, n)| n == name)
            .map(|&(bot, _)| bot)
            .ok_or_else(|| format!("unknown bot {name:?}"))
    }

    /// `nerve` scales how much force it wants before it attacks.
    fn orders(self, state: &State, nerve: f32, rng: &mut Rng) -> Orders {
        match self {
            Bot::Random => random_orders(state, rng),
            Bot::Greedy => styled(state, &aware(state, GREEDY.with_nerve(nerve), false)),
            Bot::Cautious => styled(state, &aware(state, CAUTIOUS.with_nerve(nerve), false)),
            Bot::Turtle => styled(state, &aware(state, TURTLE.with_nerve(nerve), true)),
            Bot::Planner => planner(state, rng),
        }
    }
}

#[derive(Default)]
struct Tally {
    wins: [u32; 2],
    first_wins: u32,
    draws: u32,
    at_limit: u32,
    /// Games won only because the target had fallen.
    at_drop: u32,
    turns: Vec<u16>,
    captures: u64,
}

impl Tally {
    fn merge(&mut self, other: Tally) {
        self.wins[0] += other.wins[0];
        self.wins[1] += other.wins[1];
        self.first_wins += other.first_wins;
        self.draws += other.draws;
        self.at_limit += other.at_limit;
        self.at_drop += other.at_drop;
        self.captures += other.captures;
        self.turns.extend(other.turns);
    }
}

/// Play one game. The first bot is West, and moves first in even games.
fn play(params: Params, bots: [Bot; 2], game: usize, seed: u64, tally: &mut Tally) {
    let first = if game & 1 == 0 {
        Player::West
    } else {
        Player::East
    };
    let mut state = State::new(params, first).expect("params were checked");
    // Separate streams, so that no bot can learn anything about the dice.
    let mut dice = Rng(seed);
    let mut minds = Rng(Rng(seed).next() ^ 0x5eed);
    // Two bots with the same fixed threshold attack in lockstep, which says
    // more about the threshold than about who moves first. So each game gives
    // each bot its own nerve, from 0.8 to 1.25.
    let nerve = [(); 2].map(|()| 0.8 + 0.45 * minds.below(1000) as f32 / 999.0);
    let result = loop {
        let seat = usize::from(state.to_move == Player::East);
        let orders = bots[seat].orders(&state, nerve[seat], &mut minds);
        let report =
            apply_turn(&mut state, &orders, || dice.die()).expect("bots write legal orders");
        tally.captures += report
            .assaults
            .iter()
            .filter(|a| matches!(a, AssaultResult::Fought { captured: true, .. }))
            .count() as u64;
        if report.outcome != Outcome::Ongoing {
            let mover = report.player;
            let target = params.target_for_round((state.turn - 1) / 2 + 1);
            let held = state.territories(mover);
            let wiped_out = state.territories(mover.other()) == 0;
            tally.at_limit += u32::from(held < target && !wiped_out);
            tally.at_drop += u32::from(held >= target && held < params.target && !wiped_out);
            break report.outcome;
        }
    };
    match result {
        Outcome::Win(winner) => {
            tally.wins[usize::from(winner == Player::East)] += 1;
            tally.first_wins += u32::from(winner == first);
        }
        _ => tally.draws += 1,
    }
    tally.turns.push(state.turn);
}

fn run_pair(params: Params, bots: [Bot; 2], games: usize, seed: u64, threads: usize) -> Tally {
    let next = AtomicUsize::new(0);
    let salt = (bots[0] as u64) << 8 | bots[1] as u64;
    let mut total = Tally::default();
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut tally = Tally::default();
                    loop {
                        let game = next.fetch_add(1, Ordering::Relaxed);
                        if game >= games {
                            return tally;
                        }
                        // Seeded by the game, so threads don't change results.
                        // The seed is hashed first, so that no two seeds share games.
                        let mut mix = Rng(Rng(seed).next() ^ (salt << 32) ^ game as u64);
                        play(params, bots, game, mix.next(), &mut tally);
                    }
                })
            })
            .collect();
        for worker in workers {
            total.merge(worker.join().expect("a game panicked"));
        }
    });
    total.turns.sort_unstable();
    total
}

struct Options {
    params: Params,
    games: usize,
    seed: u64,
    threads: usize,
    pair: Option<[Bot; 2]>,
}

fn number<T: std::str::FromStr>(flag: &str, text: &str) -> Result<T, String> {
    text.parse()
        .map_err(|_| format!("{flag} needs a number in range, not {text:?}"))
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut o = Options {
        params: Params::default(),
        games: 1000,
        seed: 1,
        threads: 4,
        pair: None,
    };
    // The fall flags change the default falling target one number at a time.
    let mut fall = o.params.falling_target.unwrap_or(FallingTarget {
        from_round: 1,
        every: 1,
        floor: 1,
    });
    let (mut falling, mut fixed) = (false, false);
    while let Some(flag) = args.next() {
        if flag == "--no-fall" {
            fixed = true;
            continue;
        }
        let v = args
            .next()
            .ok_or_else(|| format!("unknown option or missing value: {flag}"))?;
        let p = &mut o.params;
        let f = flag.as_str();
        match f {
            "--games" => o.games = number(f, &v)?,
            "--seed" => o.seed = number(f, &v)?,
            "--threads" => o.threads = number::<usize>(f, &v)?.max(1),
            "--pair" => {
                let (a, b) = v.split_once(',').ok_or("--pair needs two bots: a,b")?;
                o.pair = Some([Bot::parse(a)?, Bot::parse(b)?]);
            }
            "--army-cap" => p.army_cap = number(f, &v)?,
            "--start-armies" => p.start_armies = number(f, &v)?,
            "--neutral-armies" => p.neutral_armies = number(f, &v)?,
            "--reinforce-divisor" => p.reinforce_divisor = number(f, &v)?,
            "--reinforce-min" => p.reinforce_min = number(f, &v)?,
            "--narrows-bonus" => p.narrows_bonus = number(f, &v)?,
            "--round-limit" => p.round_limit = number(f, &v)?,
            "--second-extra" => p.second_mover_extra = number(f, &v)?,
            "--target" => p.target = number(f, &v)?,
            "--fall-from" => {
                fall.from_round = number(f, &v)?;
                falling = true;
            }
            "--fall-every" => {
                fall.every = number(f, &v)?;
                falling = true;
            }
            "--fall-floor" => {
                fall.floor = number(f, &v)?;
                falling = true;
            }
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    if fixed && falling {
        return Err("--no-fall can't be used with the --fall options".into());
    }
    o.params.falling_target = (!fixed).then_some(fall);
    o.params.check().map_err(|e| e.to_string())?;
    Ok(o)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let o = match options(args.into_iter()) {
        Ok(o) => o,
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };

    println!("{:?}", o.params);
    println!("seed {}", o.seed);
    println!(
        "{:<18} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>4} {:>4} {:>6} {:>7}",
        "a v b",
        "games",
        "a%",
        "b%",
        "first%",
        "draw%",
        "limit%",
        "drop%",
        "med",
        "p90",
        "cap/t",
        "secs"
    );
    let pairs: Vec<[Bot; 2]> = match o.pair {
        Some(pair) => vec![pair],
        None => (0..BOTS.len())
            .flat_map(|a| (a..BOTS.len()).map(move |b| [BOTS[a].0, BOTS[b].0]))
            .collect(),
    };
    for bots in pairs {
        let started = std::time::Instant::now();
        let t = run_pair(o.params, bots, o.games, o.seed, o.threads);
        let games = t.turns.len().max(1);
        let percent = |n: u32| 100.0 * f64::from(n) / games as f64;
        let decided = (t.wins[0] + t.wins[1]).max(1);
        let first = 100.0 * f64::from(t.first_wins) / f64::from(decided);
        let at = |share: usize| t.turns.get(games * share / 100).copied().unwrap_or(0);
        let turns: u64 = t.turns.iter().map(|&n| u64::from(n)).sum();
        println!(
            "{:<18} {:>6} {:>6.1} {:>6.1} {:>6.1} {:>6.1} {:>6.1} {:>6.1} {:>4} {:>4} {:>6.2} {:>7.1}",
            format!("{} v {}", bots[0].name(), bots[1].name()),
            t.turns.len(),
            percent(t.wins[0]),
            percent(t.wins[1]),
            first,
            percent(t.draws),
            percent(t.at_limit),
            percent(t.at_drop),
            at(50),
            at(90),
            t.captures as f64 / turns.max(1) as f64,
            started.elapsed().as_secs_f64(),
        );
    }
    ExitCode::SUCCESS
}
