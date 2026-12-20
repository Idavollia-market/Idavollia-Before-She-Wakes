//! 《冰冷的她醒来之前》权威对局状态
//!
//! 职责：
//!   1. 维护手牌、调和区、质疑牌、正面出牌与难度。
//!   2. 在全员只剩一张牌时结算监禁、调和与优先顺胜利。
//!
//! 约束：
//!   - 未公开的牌面编号不得进入公开状态。

use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    string::String,
    vec,
    vec::Vec,
};
use plugin_sdk::{PluginRng, abi::*};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::cards::{Card, Role, build_deck, hand_size, harmony_need};

/// 开局选定的难度。标准难度下，已经只剩一张的手牌不能被别人改掉。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Difficulty {
    Standard,
    Chaos,
}

/// 发牌后进入出牌阶段，最后结算胜负。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    Play,
    Over,
}

impl Stage {
    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Over => "over",
        }
    }
}

/// 正面打出、留在该玩家面前的一张牌。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct FaceUp {
    pub(super) actor_id: String,
    pub(super) card: Card,
}

/// 尚未结算的动作。目标选择和假扮在翻牌前保密。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Pending {
    /// 学级委员：对方选择要交出的手牌。
    Exchange { actor_id: String, target_id: String, offer: Card },
    /// 大小姐：拿牌的人选择交还的手牌。
    ReturnCard { actor_id: String, target_id: String },
    /// 新闻部：还没交牌的玩家，牌先暂存，全部选完再同时交给左手边。
    News { source_id: String, waiting: Vec<String>, held: Vec<(String, Card)> },
    /// 秀才：持有宇宙人的玩家决定是否假扮。牌先扣住，选定后再翻开。
    Pretend { actor_id: String, source_id: String, card: Card },
    /// 感染者：下一回合开始时可选一张调和牌。
    Infected { actor_id: String },
    /// 正面出牌还缺目标、交出的牌或调和区位置。牌仍留在手里。
    Aim { actor_id: String, card_id: String },
}

/// 终局结果，供复盘与视图使用。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Outcome {
    pub(super) harmony_total: i32,
    pub(super) harmony_ok: bool,
    pub(super) imprisoned: Vec<String>,
    pub(super) winner_ids: Vec<String>,
    pub(super) summary: String,
}

/// 由宿主持久化的完整规则状态。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Board {
    pub(super) room_id: String,
    pub(super) seats: Vec<PlayerSeatView>,
    pub(super) difficulty: Option<Difficulty>,
    pub(super) stage: Stage,
    pub(super) active: String,
    pub(super) hands: BTreeMap<String, Vec<Card>>,
    pub(super) harmony: Vec<Card>,
    pub(super) doubts: BTreeMap<String, Vec<Card>>,
    pub(super) face_up: Vec<FaceUp>,
    /// 秀才暗中观察到的「舌头」记录：键为打出秀才的玩家，值为向其打出舌头的席位集合。
    pub(super) tongues: BTreeMap<String, BTreeSet<String>>,
    /// 已经正面打出感染者、下一次轮到自己时可以拿调和牌的玩家。
    pub(super) infected_arm: BTreeSet<String>,
    /// 用图书委员看过、且现在仍在调和区的牌编号。
    pub(super) known_harmony: BTreeMap<String, BTreeSet<String>>,
    /// 风纪委员看到的手牌记录，只保留给查看者。
    pub(super) peeks: BTreeMap<String, Vec<(String, Role)>>,
    pub(super) council_id: Option<String>,
    pub(super) pending: Option<Pending>,
    pub(super) outcome: Option<Outcome>,
    /// 内部步骤说明可能含有未翻开的牌名，不得直接用作公开摘要。
    pub(super) note: String,
}

impl Board {
    /// 先进入难度选择，不发牌。
    pub(super) fn open(room_id: String, seats: Vec<PlayerSeatView>) -> Self {
        let active = seats.first().map(|seat| seat.actor_id.clone()).unwrap_or_default();
        let hands = seats
            .iter()
            .map(|seat| (seat.actor_id.clone(), Vec::new()))
            .collect();
        let doubts = seats
            .iter()
            .map(|seat| (seat.actor_id.clone(), Vec::new()))
            .collect();
        Self {
            room_id,
            seats,
            difficulty: None,
            stage: Stage::Play,
            active,
            hands,
            harmony: Vec::new(),
            doubts,
            face_up: Vec::new(),
            tongues: BTreeMap::new(),
            infected_arm: BTreeSet::new(),
            known_harmony: BTreeMap::new(),
            peeks: BTreeMap::new(),
            council_id: None,
            pending: None,
            outcome: None,
            note: String::new(),
        }
    }

    pub(super) fn encode(&self) -> Result<Value, AbiError> {
        serde_json::to_value(self).map_err(|_| AbiError::new("invalid_state", "无法编码对局状态"))
    }

    pub(super) fn decode(data: Value) -> Result<Self, AbiError> {
        serde_json::from_value(data).map_err(|_| AbiError::new("invalid_state", "无法读取对局状态"))
    }

    pub(super) fn phase(&self) -> Phase {
        Phase {
            name: self.stage.id().into(),
            round_num: 1,
            floor_mode: FloorMode::Sequential,
            active_speaker_id: (self.stage != Stage::Over).then(|| self.active.clone()),
        }
    }

    pub(super) fn player_count(&self) -> usize {
        self.seats.len()
    }

    pub(super) fn seat_name<'a>(&'a self, actor_id: &'a str) -> &'a str {
        self.seats
            .iter()
            .find(|seat| seat.actor_id == actor_id)
            .map_or(actor_id, |seat| seat.display_name.as_str())
    }

    /// 引擎按顺序调度，新闻部也只允许当前席位交牌。
    pub(super) fn can_act(&self, actor: &str) -> bool {
        self.stage != Stage::Over && self.active == actor && self.has_seat(actor)
    }

    pub(super) fn has_seat(&self, actor_id: &str) -> bool {
        self.seats.iter().any(|seat| seat.actor_id == actor_id)
    }

    /// 标准难度下，只剩一张的手牌不能被别人拿走或交换。
    pub(super) fn protects_last_card(&self) -> bool {
        self.difficulty != Some(Difficulty::Chaos)
    }

    pub(super) fn hand(&self, actor: &str) -> &[Card] {
        self.hands.get(actor).map(Vec::as_slice).unwrap_or(&[])
    }

    pub(super) fn next_seat(&self, actor: &str) -> String {
        let pos = self
            .seats
            .iter()
            .position(|seat| seat.actor_id == actor)
            .unwrap_or(0);
        self.seats[(pos + 1) % self.seats.len()].actor_id.clone()
    }

    /// 选定难度后洗牌发牌，持有学生会长的玩家先手。
    pub(super) fn begin(&mut self, difficulty: Difficulty, rng: &mut impl PluginRng, events: &mut Vec<NewEvent>) -> Result<(), AbiError> {
        self.difficulty = Some(difficulty);
        self.stage = Stage::Play;
        let mut deck = build_deck(self.player_count());
        rng.shuffle(&mut deck);
        let each = hand_size(self.player_count());
        for _ in 0..each {
            for seat in self.seats.clone() {
                let card = deck.remove(0);
                events.push(personal_event(
                    "card_dealt",
                    &seat.actor_id,
                    json!({"card_id": card.id, "role": card.role.name()}),
                ));
                self.hands.get_mut(&seat.actor_id).expect("席位已建立").push(card);
            }
        }
        let council = self
            .seats
            .iter()
            .find(|seat| self.hand(&seat.actor_id).iter().any(|card| card.role == Role::Council))
            .map(|seat| seat.actor_id.clone())
            .unwrap_or_else(|| self.seats[0].actor_id.clone());
        self.council_id = Some(council.clone());
        self.active = council.clone();
        let name = String::from(self.seat_name(&council));
        self.note = format!("{name}持有学生会长，由该玩家先手。");
        events.push(public_event(
            "council_declared",
            Some(&council),
            json!({"summary": self.note}),
        ));
        self.enter_turn(&council, events);
        Ok(())
    }

    /// 进入某玩家的回合。感染者若仍正面留在面前，先询问是否拿调和牌。
    pub(super) fn enter_turn(&mut self, actor: &str, events: &mut Vec<NewEvent>) {
        self.active = actor.into();
        let armed = self.infected_arm.remove(actor);
        let still = self
            .face_up
            .iter()
            .any(|played| played.actor_id == actor && played.card.role == Role::Infected);
        if armed && still && !self.harmony.is_empty() {
            self.pending = Some(Pending::Infected { actor_id: actor.into() });
            self.note = format!("{}的感染者仍在面前，可以先从调和区拿一张牌。", self.seat_name(actor));
            return;
        }
        self.pending = None;
        if self.hand(actor).len() <= 1 {
            self.advance(events);
            return;
        }
        self.note = format!("轮到{}出牌。", self.seat_name(actor));
    }

    /// 顺时针找到下一个还要行动的玩家。绕回后若发起者仍有牌，则轮到他继续。
    pub(super) fn advance(&mut self, events: &mut Vec<NewEvent>) {
        if self.stage == Stage::Over {
            return;
        }
        let start = self.active.clone();
        let mut cursor = self.next_seat(&start);
        loop {
            if self.hand(&cursor).len() > 1 || self.infected_ready(&cursor) {
                self.enter_turn(&cursor, events);
                return;
            }
            self.infected_arm.remove(&cursor);
            cursor = self.next_seat(&cursor);
            if cursor == start {
                if self.hand(&start).len() > 1 || self.infected_ready(&start) {
                    self.enter_turn(&start, events);
                } else {
                    self.infected_arm.remove(&start);
                    self.judge(events);
                }
                return;
            }
        }
    }

    fn infected_ready(&self, actor: &str) -> bool {
        self.infected_arm.contains(actor)
            && !self.harmony.is_empty()
            && self.face_up.iter().any(|played| {
                played.actor_id == actor && played.card.role == Role::Infected
            })
    }

    /// 监禁、调和，再按优先顺决定胜利者。先成立的优先顺会让更后面的身份失败。
    pub(super) fn judge(&mut self, events: &mut Vec<NewEvent>) {
        let imprisoned = self.imprisoned();
        let harmony_total: i32 = self.harmony.iter().map(|card| card.role.mp()).sum();
        let harmony_ok = harmony_total >= harmony_need(self.player_count());
        let culprit = self.identity_holder(Role::Culprit);
        let culprit_free = culprit.as_ref().is_some_and(|id| !imprisoned.iter().any(|held| held == id));
        let mut winner_ids = Vec::new();
        let mut reason = "none";
        if let Some(alien) = self.identity_holder(Role::Alien)
            && imprisoned.iter().any(|id| id == &alien)
        {
            winner_ids.push(alien);
            reason = "alien";
        }
        if winner_ids.is_empty() && !harmony_ok {
            winner_ids.extend(self.identity_holders(Role::Infected));
            if !winner_ids.is_empty() {
                reason = "infected";
            }
        }
        if winner_ids.is_empty() && culprit_free {
            if let Some(id) = culprit {
                winner_ids.push(id);
            }
            winner_ids.extend(self.identity_holders(Role::Accomplice));
            if !winner_ids.is_empty() {
                reason = "culprit";
            }
        }
        if winner_ids.is_empty() && harmony_ok {
            for seat in &self.seats {
                if self.identity(&seat.actor_id).is_some_and(|role| role.priority() == 4) {
                    winner_ids.push(seat.actor_id.clone());
                }
            }
            if !winner_ids.is_empty() {
                reason = "harmony";
            }
        }
        if winner_ids.is_empty() {
            winner_ids.extend(self.identity_holders(Role::Home));
            if !winner_ids.is_empty() {
                reason = "home";
            }
        }
        let names: Vec<_> = winner_ids.iter().map(|id| self.seat_name(id)).collect();
        let identities: Vec<_> = self.seats.iter().map(|seat| {
            let role = self.identity(&seat.actor_id);
            json!({
                "actor_id": seat.actor_id,
                "name": seat.display_name,
                "role": role.map(|item| item.name()).unwrap_or("没有手牌"),
                "asset_id": role.map(|item| item.asset_id()),
            })
        }).collect::<Vec<_>>();
        let roster = identities.iter().map(|item| {
            format!("{}是{}", item["name"].as_str().unwrap_or(""), item["role"].as_str().unwrap_or(""))
        }).collect::<Vec<_>>().join("，");
        let prison = if imprisoned.is_empty() {
            "没有人被监禁".into()
        } else {
            let held: Vec<_> = imprisoned.iter().map(|id| self.seat_name(id)).collect();
            format!("{}被监禁", held.join("、"))
        };
        let ending = if names.is_empty() {
            "没有身份达成胜利。".into()
        } else {
            format!("{}获胜。", names.join("、"))
        };
        let summary = format!(
            "{roster}。{prison}。调和{}，能力值 {harmony_total}。{ending}",
            if harmony_ok { "成功" } else { "失败" }
        );
        self.note = summary.clone();
        self.outcome = Some(Outcome {
            harmony_total,
            harmony_ok,
            imprisoned: imprisoned.clone(),
            winner_ids,
            summary: summary.clone(),
        });
        self.stage = Stage::Over;
        self.pending = None;
        events.push(public_event(
            "game_resolved",
            None,
            json!({
                "reason": reason,
                "summary": summary,
                "harmony_ok": harmony_ok,
                "harmony_total": harmony_total,
                "identities": identities,
                "imprisoned": imprisoned,
            }),
        ));
    }

    /// 按全员质疑牌能力值总和（无牌或负分均按 0 计）判定监禁：最高分大于 0 且非全员同分时，最高分玩家被监禁。
    pub(super) fn imprisoned(&self) -> Vec<String> {
        if self.seats.is_empty() {
            return Vec::new();
        }
        let scored: Vec<(String, i32)> = self
            .seats
            .iter()
            .map(|seat| {
                let total: i32 = self
                    .doubts
                    .get(&seat.actor_id)
                    .map(|cards| cards.iter().map(|card| card.role.mp()).sum())
                    .unwrap_or(0);
                (seat.actor_id.clone(), total.max(0))
            })
            .collect();
        let max = scored.iter().map(|(_, score)| *score).max().unwrap_or(0);
        if max <= 0 {
            return Vec::new();
        }
        let top: Vec<String> = scored
            .iter()
            .filter(|(_, score)| *score == max)
            .map(|(id, _)| id.clone())
            .collect();
        if top.len() == scored.len() {
            Vec::new()
        } else {
            top
        }
    }

    pub(super) fn identity(&self, actor: &str) -> Option<Role> {
        self.hand(actor).last().map(|card| card.role)
    }

    fn identity_holder(&self, role: Role) -> Option<String> {
        self.seats.iter().find_map(|seat| {
            (self.identity(&seat.actor_id) == Some(role)).then(|| seat.actor_id.clone())
        })
    }

    fn identity_holders(&self, role: Role) -> Vec<String> {
        self.seats
            .iter()
            .filter(|seat| self.identity(&seat.actor_id) == Some(role))
            .map(|seat| seat.actor_id.clone())
            .collect()
    }

    pub(super) fn victory(&self) -> Option<VictoryResult> {
        let outcome = self.outcome.as_ref()?;
        Some(VictoryResult {
            winning_teams: Vec::new(),
            winner_ids: outcome.winner_ids.clone(),
            reason: "identity".into(),
            summary: outcome.summary.clone(),
        })
    }

    pub(super) fn take_hand(&mut self, actor: &str, card_id: &str) -> Result<Card, AbiError> {
        let hand = self
            .hands
            .get_mut(actor)
            .ok_or_else(|| AbiError::new("invalid_state", "缺少手牌"))?;
        let index = hand
            .iter()
            .position(|card| card.id == card_id)
            .ok_or_else(|| AbiError::new("invalid_card", "手牌中没有这张牌"))?;
        Ok(hand.remove(index))
    }
}

pub(super) fn public_event(kind: &str, actor: Option<&str>, payload: Value) -> NewEvent {
    NewEvent {
        event_type: kind.into(),
        actor_id: actor.map(String::from),
        payload,
        visibility: VisibilityScope::Public,
    }
}

pub(super) fn personal_event(kind: &str, actor: &str, payload: Value) -> NewEvent {
    NewEvent {
        event_type: kind.into(),
        actor_id: Some(actor.into()),
        payload,
        visibility: VisibilityScope::Players { targets: vec![actor.into()] },
    }
}
