//! 出牌、响应与超时兜底
//!
//! 职责：
//!   1. 校验正面出牌、放入调和区、质疑，以及学级委员、大小姐、新闻部和秀才的后续响应。
//!   2. 标准难度下拒绝改动只剩一张的手牌。
//!
//! 约束：
//!   - 除大小姐随机抽牌外，出牌不消耗随机数。

use alloc::{format, string::String, vec::Vec};
use plugin_sdk::{PluginRng, abi::*};
use serde_json::{Map, Value, json};

use super::{
    cards::{Card, Role},
    state::{Board, FaceUp, Pending, Stage, personal_event, public_event},
};

/// 已通过规则检查的动作。
pub(super) enum Action {
    Harmony(String),
    Doubt {
        card_id: String,
        target_id: String,
    },
    Face {
        card_id: String,
        target_id: Option<String>,
        give_id: Option<String>,
        slot: Option<usize>,
    },
    Answer(String),
    PassCard(String),
    Pretend(bool),
    TakeHarmony(Option<usize>),
    Skip,
}

struct FaceRequest<'a> {
    card_id: &'a str,
    target: Option<&'a str>,
    give_id: Option<&'a str>,
    slot: Option<usize>,
}

pub(super) struct Rejection(&'static str, &'static str, &'static str);

impl Rejection {
    pub(super) fn validation(self) -> ValidationResult {
        ValidationResult::Invalid {
            code: self.0.into(),
            message: self.1.into(),
            hint: Some(self.2.into()),
        }
    }

    pub(super) fn abi(self) -> AbiError {
        AbiError::new(self.0, self.1)
    }
}

impl Board {
    pub(super) fn parse_action(
        &self,
        actor: &str,
        action: &GameAction,
    ) -> Result<Action, Rejection> {
        if self.stage == Stage::Over {
            return Err(Rejection("game_over", "对局已经结束", "不能再提交动作。"));
        }
        if !self.can_act(actor) {
            return Err(Rejection("not_your_turn", "还没轮到你", "请等待当前席位。"));
        }
        let object = action.payload.as_object().ok_or(Rejection(
            "invalid_payload",
            "动作载荷必须是对象",
            "请按当前动作的字段提交。",
        ))?;
        match (
            self.stage,
            self.pending.as_ref(),
            action.action_type.as_str(),
        ) {
            (Stage::Play, Some(Pending::Exchange { target_id, .. }), "answer")
                if actor == target_id =>
            {
                Ok(Action::Answer(text(object, "card_id")?.into()))
            }
            (Stage::Play, Some(Pending::ReturnCard { actor_id, .. }), "answer")
                if actor == actor_id =>
            {
                Ok(Action::Answer(text(object, "card_id")?.into()))
            }
            (Stage::Play, Some(Pending::News { waiting, .. }), "pass_card")
                if waiting.first().is_some_and(|id| id == actor) =>
            {
                Ok(Action::PassCard(text(object, "card_id")?.into()))
            }
            (Stage::Play, Some(Pending::Pretend { actor_id, .. }), "pretend")
                if actor == actor_id =>
            {
                Ok(Action::Pretend(bool_field(object, "yes")?))
            }
            (Stage::Play, Some(Pending::Infected { actor_id }), "take_harmony")
                if actor == actor_id =>
            {
                Ok(Action::TakeHarmony(number(object, "slot")))
            }
            (Stage::Play, Some(Pending::Infected { actor_id }), "skip") if actor == actor_id => {
                Ok(Action::Skip)
            }
            (Stage::Play, Some(Pending::Aim { actor_id, card_id }), "aim") if actor == actor_id => {
                let target_id = optional_text(object, "target_id");
                let give_id = optional_text(object, "give_id");
                let slot = number(object, "slot");
                self.face_ready(
                    actor,
                    card_id,
                    target_id.as_deref(),
                    give_id.as_deref(),
                    slot,
                )?;
                Ok(Action::Face {
                    card_id: card_id.clone(),
                    target_id,
                    give_id,
                    slot,
                })
            }
            (Stage::Play, None, "harmony") => {
                let card_id = text(object, "card_id")?;
                self.playable(actor, card_id)?;
                Ok(Action::Harmony(card_id.into()))
            }
            (Stage::Play, None, "doubt") => {
                let card_id = text(object, "card_id")?;
                let target_id = text(object, "target_id")?;
                self.playable(actor, card_id)?;
                if !self.has_seat(target_id) {
                    return Err(Rejection(
                        "invalid_target",
                        "质疑目标不存在",
                        "请改选一名在座玩家。",
                    ));
                }
                Ok(Action::Doubt {
                    card_id: card_id.into(),
                    target_id: target_id.into(),
                })
            }
            (Stage::Play, None, "face") => {
                let card_id = text(object, "card_id")?;
                let target_id = optional_text(object, "target_id");
                let give_id = optional_text(object, "give_id");
                let slot = number(object, "slot");
                self.face_ready(
                    actor,
                    card_id,
                    target_id.as_deref(),
                    give_id.as_deref(),
                    slot,
                )?;
                Ok(Action::Face {
                    card_id: card_id.into(),
                    target_id,
                    give_id,
                    slot,
                })
            }
            _ => Err(Rejection(
                "illegal_action",
                "当前不能提交这个动作",
                "请查看可用行动。",
            )),
        }
    }

    pub(super) fn apply(
        &mut self,
        actor: &str,
        action: Action,
        rng: &mut impl PluginRng,
        events: &mut Vec<NewEvent>,
    ) -> Result<(), AbiError> {
        match action {
            Action::Harmony(card_id) => self.play_hidden(actor, &card_id, None, events)?,
            Action::Doubt { card_id, target_id } => {
                self.play_hidden(actor, &card_id, Some(&target_id), events)?
            }
            Action::Face {
                card_id,
                target_id,
                give_id,
                slot,
            } => self.play_face(
                actor,
                FaceRequest {
                    card_id: &card_id,
                    target: target_id.as_deref(),
                    give_id: give_id.as_deref(),
                    slot,
                },
                rng,
                events,
            )?,
            Action::Answer(card_id) => self.answer(actor, &card_id, events)?,
            Action::PassCard(card_id) => self.pass_card(actor, &card_id, events)?,
            Action::Pretend(yes) => self.pretend(actor, yes, events)?,
            Action::TakeHarmony(slot) => self.take_harmony(actor, slot, events)?,
            Action::Skip => {
                self.pending = None;
                if self.hand(actor).len() <= 1 {
                    self.advance(events);
                } else {
                    self.note = format!("轮到{}出牌。", self.seat_name(actor));
                }
            }
        }
        Ok(())
    }

    fn play_hidden(
        &mut self,
        actor: &str,
        card_id: &str,
        doubt_target: Option<&str>,
        events: &mut Vec<NewEvent>,
    ) -> Result<(), AbiError> {
        self.ensure_can_spend(actor)?;
        let card = self.take_playable(actor, card_id)?;
        if let Some(target) = doubt_target {
            if !self.has_seat(target) {
                return Err(AbiError::new("invalid_target", "质疑目标不存在"));
            }
            self.doubts
                .get_mut(target)
                .expect("质疑区已建立")
                .push(card.clone());
            events.push(public_event("doubt_placed", Some(actor), json!({"target_id": target, "summary": format!("{}向{}提出质疑。", self.seat_name(actor), self.seat_name(target))})));
        } else {
            self.harmony.push(card.clone());
            events.push(public_event(
                "harmony_placed",
                Some(actor),
                json!({"summary": format!("{}把一张牌放进调和区。", self.seat_name(actor))}),
            ));
        }
        events.push(personal_event(
            "card_placed",
            actor,
            json!({"card_id": card.id, "role": card.role.name()}),
        ));
        self.finish_spend(actor, events);
        Ok(())
    }

    fn play_face(
        &mut self,
        actor: &str,
        request: FaceRequest<'_>,
        rng: &mut impl PluginRng,
        events: &mut Vec<NewEvent>,
    ) -> Result<(), AbiError> {
        let FaceRequest {
            card_id,
            target,
            give_id,
            slot,
        } = request;
        self.ensure_can_spend(actor)?;
        let role = self
            .hand(actor)
            .iter()
            .find(|card| card.id == card_id)
            .map(|card| card.role)
            .ok_or_else(|| AbiError::new("invalid_card", "手牌中没有这张牌"))?;
        if self.defer_aim(actor, role, target, give_id, slot) {
            self.pending = Some(Pending::Aim {
                actor_id: actor.into(),
                card_id: card_id.into(),
            });
            self.note = match role {
                Role::ClassRep => format!(
                    "请再点一张要交出的手牌，然后点一名玩家，完成「{}」。",
                    role.name()
                ),
                Role::Home => format!(
                    "请再点一张要换出的手牌，然后点调和区的位置，完成「{}」。",
                    role.name()
                ),
                Role::Health => "请点一张其他玩家打出的牌收回手牌。不能收回保健委员。".into(),
                _ => format!("请点一名玩家，完成「{}」。", role.name()),
            };
            return Ok(());
        }
        if matches!(self.pending, Some(Pending::Aim { .. })) {
            self.pending = None;
        }
        let card = self.take_playable(actor, card_id)?;
        let role = card.role;
        // 有宇宙人在场时先扣住秀才，等假扮选定后再翻开，避免先亮犯人牌。
        if role == Role::Genius
            && let Some(alien) = self.seat_holding(Role::Alien)
        {
            events.push(personal_event(
                "card_placed",
                actor,
                json!({"card_id": card.id, "role": role.name()}),
            ));
            self.pending = Some(Pending::Pretend {
                actor_id: alien.clone(),
                source_id: actor.into(),
                card,
            });
            self.active = alien;
            self.note = "秀才正在暗中观察桌面。".into();
            return Ok(());
        }
        events.push(personal_event(
            "card_placed",
            actor,
            json!({"card_id": card.id, "role": role.name()}),
        ));
        self.face_up.push(FaceUp {
            actor_id: actor.into(),
            card: card.clone(),
        });
        events.push(public_event(
            "card_face_up",
            Some(actor),
            json!({"role": role.name(), "asset_id": role.asset_id(), "summary": format!("{}正面打出{}。", self.seat_name(actor), role.name())}),
        ));
        match role {
            Role::Infected => {
                self.infected_arm.insert(actor.into());
            }
            Role::ClassRep => {
                let target = self.require_other(actor, target)?;
                let give_id =
                    give_id.ok_or_else(|| AbiError::new("missing_card", "请选择要交出的手牌"))?;
                self.ensure_can_give(&target)?;
                self.ensure_can_give(actor)?;
                let offer = self.take_hand(actor, give_id)?;
                self.pending = Some(Pending::Exchange {
                    actor_id: actor.into(),
                    target_id: target.clone(),
                    offer,
                });
                self.active = target.clone();
                self.note = format!(
                    "请{}选择一张手牌与{}交换。",
                    self.seat_name(&target),
                    self.seat_name(actor)
                );
                return Ok(());
            }
            Role::Lady => {
                let target = self.require_other(actor, target)?;
                self.ensure_can_give(&target)?;
                let hand = self.hands.get_mut(&target).expect("目标有手牌");
                let index = rng.gen_range_usize(0..hand.len());
                let stolen = hand.remove(index);
                events.push(personal_event(
                    "card_stolen",
                    actor,
                    json!({"card_id": stolen.id, "role": stolen.role.name(), "from": target}),
                ));
                self.hands.get_mut(actor).expect("自己有手牌").push(stolen);
                self.pending = Some(Pending::ReturnCard {
                    actor_id: actor.into(),
                    target_id: target.clone(),
                });
                self.note = format!(
                    "请{}交还一张手牌给{}。",
                    self.seat_name(actor),
                    self.seat_name(&target)
                );
                return Ok(());
            }
            Role::News => {
                let waiting = self.news_waiters();
                if waiting.is_empty() {
                    self.finish_spend(actor, events);
                    return Ok(());
                }
                self.pending = Some(Pending::News {
                    source_id: actor.into(),
                    waiting: waiting.clone(),
                    held: Vec::new(),
                });
                self.active = waiting[0].clone();
                self.note = "请每位玩家选择一张手牌交给左手边。".into();
                return Ok(());
            }
            Role::Genius => {
                if let Some(culprit) = self.seat_holding(Role::Culprit) {
                    self.mark_tongue(actor, &culprit, events);
                }
            }
            Role::Discipline => {
                let target = self.require_other(actor, target)?;
                let roles: Vec<_> = self
                    .hand(&target)
                    .iter()
                    .map(|item| item.role.name())
                    .collect();
                self.peeks.insert(
                    actor.into(),
                    self.hand(&target)
                        .iter()
                        .map(|item| (target.clone(), item.role))
                        .collect(),
                );
                let seen = if roles.is_empty() {
                    format!("{}没有手牌。", self.seat_name(&target))
                } else {
                    format!(
                        "你看到{}的手牌：{}。",
                        self.seat_name(&target),
                        roles.join("、")
                    )
                };
                events.push(personal_event(
                    "hand_peeked",
                    actor,
                    json!({"target_id": target, "roles": roles, "summary": seen}),
                ));
                events.push(public_event(
                    "hand_peeked",
                    Some(actor),
                    json!({"summary": format!("{}查看了{}的手牌。", self.seat_name(actor), self.seat_name(&target))}),
                ));
            }
            Role::Library => {
                let known = self.harmony.iter().map(|item| item.id.clone()).collect();
                let roles: Vec<_> = self.harmony.iter().map(|item| item.role.name()).collect();
                self.known_harmony.insert(actor.into(), known);
                let seen = if roles.is_empty() {
                    "调和区现在没有牌。".into()
                } else {
                    format!("你看到调和区：{}。", roles.join("、"))
                };
                events.push(personal_event(
                    "harmony_peeked",
                    actor,
                    json!({"roles": roles, "summary": seen}),
                ));
                events.push(public_event(
                    "harmony_peeked",
                    Some(actor),
                    json!({"summary": format!("{}查看了调和区。", self.seat_name(actor))}),
                ));
            }
            Role::Health => self.reclaim(actor, slot, events)?,
            Role::Accomplice => {
                let to = self.require_other(actor, target)?;
                let pile_len = self.doubts.get(actor).map(Vec::len).unwrap_or(0);
                if pile_len > 0 {
                    let pick = slot.unwrap_or(0);
                    if pick >= pile_len {
                        return Err(AbiError::new("invalid_slot", "你面前没有这张质疑牌"));
                    }
                    let moved = self
                        .doubts
                        .get_mut(actor)
                        .expect("质疑区已建立")
                        .remove(pick);
                    self.doubts
                        .get_mut(to.as_str())
                        .expect("质疑区已建立")
                        .push(moved);
                    events.push(public_event(
                        "doubt_moved",
                        Some(actor),
                        json!({"to": to, "summary": format!("{}把自己面前的一张质疑牌移到{}面前。", self.seat_name(actor), self.seat_name(&to))}),
                    ));
                }
            }
            Role::Home => {
                let give_id =
                    give_id.ok_or_else(|| AbiError::new("missing_card", "请选择要换出的手牌"))?;
                let slot =
                    slot.ok_or_else(|| AbiError::new("missing_slot", "请选择调和区的一张牌"))?;
                if slot >= self.harmony.len() {
                    return Err(AbiError::new("invalid_slot", "调和区没有这张牌"));
                }
                let given = self.take_hand(actor, give_id)?;
                let taken = self.harmony.remove(slot);
                self.harmony.insert(slot, given);
                self.hands.get_mut(actor).expect("自己有手牌").push(taken);
            }
            Role::Council | Role::Alien | Role::Culprit => {}
        }
        self.finish_spend(actor, events);
        Ok(())
    }

    fn answer(
        &mut self,
        _actor: &str,
        card_id: &str,
        events: &mut Vec<NewEvent>,
    ) -> Result<(), AbiError> {
        match self.pending.clone() {
            Some(Pending::Exchange {
                actor_id,
                target_id,
                offer,
            }) => {
                self.ensure_can_give(&target_id)?;
                let reply = self.take_hand(&target_id, card_id)?;
                self.hands
                    .get_mut(&actor_id)
                    .expect("发起者有手牌")
                    .push(reply);
                self.hands
                    .get_mut(&target_id)
                    .expect("目标有手牌")
                    .push(offer);
                events.push(public_event("cards_exchanged", Some(&actor_id), json!({"target_id": target_id, "summary": format!("{}与{}交换了一张手牌。", self.seat_name(&actor_id), self.seat_name(&target_id))})));
                self.pending = None;
                self.active = actor_id.clone();
                self.finish_spend(&actor_id, events);
            }
            Some(Pending::ReturnCard {
                actor_id,
                target_id,
            }) => {
                let card = self.take_hand(&actor_id, card_id)?;
                self.hands
                    .get_mut(&target_id)
                    .expect("目标有手牌")
                    .push(card);
                events.push(public_event("card_returned", Some(&actor_id), json!({"target_id": target_id, "summary": format!("{}交还了一张牌给{}。", self.seat_name(&actor_id), self.seat_name(&target_id))})));
                self.pending = None;
                self.finish_spend(&actor_id, events);
            }
            _ => return Err(AbiError::new("illegal_action", "当前不用交牌")),
        }
        Ok(())
    }

    fn pass_card(
        &mut self,
        actor: &str,
        card_id: &str,
        events: &mut Vec<NewEvent>,
    ) -> Result<(), AbiError> {
        let Some(Pending::News {
            source_id,
            mut waiting,
            mut held,
        }) = self.pending.clone()
        else {
            return Err(AbiError::new("illegal_action", "当前不用传牌"));
        };
        if !waiting.first().is_some_and(|id| id == actor) {
            return Err(AbiError::new("illegal_action", "你不用传牌"));
        }
        self.ensure_can_give(actor)?;
        let card = self.take_hand(actor, card_id)?;
        let receiver = self.next_seat(actor);
        held.push((receiver, card));
        waiting.retain(|id| id != actor);
        events.push(public_event("card_passed", Some(actor), json!({"summary": format!("{}选出了一张手牌，准备交给左手边。", self.seat_name(actor))})));
        if let Some(next) = waiting.first().cloned() {
            self.pending = Some(Pending::News {
                source_id,
                waiting,
                held,
            });
            self.active = next;
        } else {
            for (receiver, card) in held {
                self.hands
                    .get_mut(&receiver)
                    .expect("左手边有手牌")
                    .push(card);
            }
            self.pending = None;
            self.finish_spend(&source_id, events);
        }
        Ok(())
    }

    fn pretend(
        &mut self,
        actor: &str,
        yes: bool,
        events: &mut Vec<NewEvent>,
    ) -> Result<(), AbiError> {
        let Some(Pending::Pretend { source_id, card, .. }) = self.pending.clone() else {
            return Err(AbiError::new("illegal_action", "当前不用假扮"));
        };
        let role = card.role;
        self.face_up.push(FaceUp {
            actor_id: source_id.clone(),
            card,
        });
        events.push(public_event(
            "card_face_up",
            Some(source_id.as_str()),
            json!({"role": role.name(), "asset_id": role.asset_id(), "summary": format!("{}正面打出{}。", self.seat_name(&source_id), role.name())}),
        ));
        if let Some(culprit) = self.seat_holding(Role::Culprit) {
            self.mark_tongue(&source_id, &culprit, events);
        }
        if yes {
            self.mark_tongue(&source_id, actor, events);
        }
        self.pending = None;
        self.finish_spend(&source_id, events);
        Ok(())
    }

    /// 手牌里持有该角色的席位。
    fn seat_holding(&self, role: Role) -> Option<String> {
        self.seats.iter().find_map(|seat| {
            self.hand(&seat.actor_id)
                .iter()
                .any(|item| item.role == role)
                .then(|| seat.actor_id.clone())
        })
    }

    /// 只告诉秀才：这名玩家亮出犯人牌。真犯人和假扮成功用同一张牌面。
    fn mark_tongue(&mut self, source_id: &str, target: &str, events: &mut Vec<NewEvent>) {
        let seen = self.tongues.entry(source_id.into()).or_default();
        if !seen.insert(target.into()) {
            return;
        }
        events.push(personal_event(
            "tongue",
            source_id,
            json!({
                "target_id": target,
                "role": Role::Culprit.name(),
                "asset_id": Role::Culprit.asset_id(),
                "summary": format!("只有你看到{}打出「舌头」。", self.seat_name(target))
            }),
        ));
    }

    fn take_harmony(
        &mut self,
        actor: &str,
        slot: Option<usize>,
        events: &mut Vec<NewEvent>,
    ) -> Result<(), AbiError> {
        let slot = slot.unwrap_or(0);
        if slot >= self.harmony.len() {
            return Err(AbiError::new("invalid_slot", "调和区没有这张牌"));
        }
        let card = self.harmony.remove(slot);
        events.push(personal_event(
            "harmony_taken",
            actor,
            json!({"card_id": card.id, "role": card.role.name()}),
        ));
        events.push(public_event(
            "harmony_taken",
            Some(actor),
            json!({"summary": format!("{}从调和区拿了一张牌。", self.seat_name(actor))}),
        ));
        self.hands.get_mut(actor).expect("自己有手牌").push(card);
        self.pending = None;
        if self.hand(actor).len() <= 1 {
            self.advance(events);
        } else {
            self.note = format!("轮到{}出牌。", self.seat_name(actor));
        }
        Ok(())
    }

    fn finish_spend(&mut self, actor: &str, events: &mut Vec<NewEvent>) {
        self.pending = None;
        self.active = actor.into();
        if self.hands.values().all(|hand| hand.len() <= 1) && self.infected_arm.is_empty() {
            self.judge(events);
        } else {
            self.advance(events);
        }
    }

    fn playable(&self, actor: &str, card_id: &str) -> Result<(), Rejection> {
        if self.hand(actor).len() <= 1 || self.hand(actor).iter().all(|card| !card.role.can_play())
        {
            return Err(Rejection(
                "cannot_play",
                "最后一张身份牌不能主动打出",
                "请保留身份牌。",
            ));
        }
        let Some(card) = self.hand(actor).iter().find(|card| card.id == card_id) else {
            return Err(Rejection(
                "invalid_card",
                "手牌中没有这张牌",
                "请改选自己的手牌。",
            ));
        };
        if !card.role.can_play() {
            return Err(Rejection(
                "culprit_unplayable",
                "犯人不能主动打出",
                "请改出其他牌。",
            ));
        }
        Ok(())
    }

    /// 正面出牌在改状态前先确认目标、交出的牌和位置都合法。
    fn face_ready(
        &self,
        actor: &str,
        card_id: &str,
        target: Option<&str>,
        give_id: Option<&str>,
        slot: Option<usize>,
    ) -> Result<(), Rejection> {
        self.playable(actor, card_id)?;
        if give_id == Some(card_id) {
            return Err(Rejection(
                "invalid_card",
                "不能用同一张牌完成两个步骤",
                "请另选一张手牌。",
            ));
        }
        let role = self
            .hand(actor)
            .iter()
            .find(|card| card.id == card_id)
            .expect("手牌已确认")
            .role;
        if self.defer_aim(actor, role, target, give_id, slot) {
            return Ok(());
        }
        match role {
            Role::ClassRep => {
                self.other_ready(actor, target)?;
                let give_id = give_id.ok_or(Rejection(
                    "missing_card",
                    "请选择要交出的手牌",
                    "学级委员需要再选一张手牌。",
                ))?;
                self.held(actor, give_id)?;
                self.can_give(actor, 1)?;
                self.can_give(target.expect("目标已确认"), 0)?;
            }
            Role::Lady => {
                let target = self.other_ready(actor, target)?;
                self.can_give(target, 0)?;
            }
            Role::Discipline => {
                self.other_ready(actor, target)?;
            }
            Role::Home => {
                let give_id = give_id.ok_or(Rejection(
                    "missing_card",
                    "请选择要换出的手牌",
                    "归宅部需要再选一张手牌。",
                ))?;
                self.held(actor, give_id)?;
                let slot = slot.ok_or(Rejection(
                    "missing_slot",
                    "请选择调和区的一张牌",
                    "位置从 0 开始。",
                ))?;
                if slot >= self.harmony.len() {
                    return Err(Rejection(
                        "invalid_slot",
                        "调和区没有这张牌",
                        "请改选调和区位置。",
                    ));
                }
            }
            Role::Health => {
                let count = self.reclaimable_slots(actor).len();
                if let Some(pick) = slot {
                    if pick >= count {
                        return Err(Rejection(
                            "invalid_slot",
                            "没有这张可以收回的牌",
                            "请改选其他玩家打出的、不是保健委员的牌。",
                        ));
                    }
                }
            }
            Role::Accomplice => {
                self.other_ready(actor, target)?;
                let pile_len = self.doubts.get(actor).map(Vec::len).unwrap_or(0);
                if pile_len > 0 && slot.unwrap_or(0) >= pile_len {
                    return Err(Rejection(
                        "invalid_slot",
                        "你面前没有这张质疑牌",
                        "位置从 0 开始。",
                    ));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// 正面技能还缺对象时先收成后续点选，不在这一步改手牌。
    fn defer_aim(
        &self,
        actor: &str,
        role: Role,
        target: Option<&str>,
        give_id: Option<&str>,
        slot: Option<usize>,
    ) -> bool {
        match role {
            Role::ClassRep => target.is_none() || give_id.is_none(),
            Role::Lady | Role::Discipline | Role::Accomplice => target.is_none(),
            Role::Home => give_id.is_none() || slot.is_none(),
            Role::Health => slot.is_none() && self.reclaimable_slots(actor).len() > 1,
            _ => false,
        }
    }

    /// 其他玩家已经打出、且不是保健委员的牌。保健委员不能收回保健委员。
    pub(super) fn reclaimable_slots(&self, actor: &str) -> Vec<usize> {
        self.face_up
            .iter()
            .enumerate()
            .filter(|(_, played)| played.actor_id != actor && played.card.role != Role::Health)
            .map(|(index, _)| index)
            .collect()
    }

    fn reclaim(
        &mut self,
        actor: &str,
        slot: Option<usize>,
        events: &mut Vec<NewEvent>,
    ) -> Result<(), AbiError> {
        let indexes = self.reclaimable_slots(actor);
        if indexes.is_empty() {
            return Ok(());
        }
        let pick = slot.unwrap_or(0);
        if pick >= indexes.len() {
            return Err(AbiError::new("invalid_slot", "没有这张可以收回的牌"));
        }
        let played = self.face_up.remove(indexes[pick]);
        events.push(public_event(
            "card_reclaimed",
            Some(actor),
            json!({
                "from": played.actor_id,
                "role": played.card.role.name(),
                "face_index": indexes[pick],
                "summary": format!(
                    "{}收回了{}打出的{}。",
                    self.seat_name(actor),
                    self.seat_name(&played.actor_id),
                    played.card.role.name()
                )
            }),
        ));
        events.push(personal_event(
            "card_placed",
            actor,
            json!({"card_id": played.card.id, "role": played.card.role.name()}),
        ));
        self.hands
            .get_mut(actor)
            .expect("自己有手牌")
            .push(played.card);
        Ok(())
    }

    fn held(&self, actor: &str, card_id: &str) -> Result<(), Rejection> {
        if self.hand(actor).iter().any(|card| card.id == card_id) {
            Ok(())
        } else {
            Err(Rejection(
                "invalid_card",
                "手牌中没有这张牌",
                "请改选自己的手牌。",
            ))
        }
    }

    fn seat_ready<'a>(&self, target: Option<&'a str>) -> Result<&'a str, Rejection> {
        let target = target.ok_or(Rejection(
            "missing_target",
            "请选择一名玩家",
            "需要指定席位。",
        ))?;
        if self.has_seat(target) {
            Ok(target)
        } else {
            Err(Rejection(
                "invalid_target",
                "目标不存在",
                "请改选在座玩家。",
            ))
        }
    }

    fn other_ready<'a>(&self, actor: &str, target: Option<&'a str>) -> Result<&'a str, Rejection> {
        let target = self.seat_ready(target)?;
        if target == actor {
            Err(Rejection(
                "invalid_target",
                "不能指定自己",
                "请改选其他玩家。",
            ))
        } else {
            Ok(target)
        }
    }

    /// `removing` 是即将先打出的张数。标准难度下，交出后必须还能留下身份牌。
    fn can_give(&self, actor: &str, removing: usize) -> Result<(), Rejection> {
        let left = self.hand(actor).len().saturating_sub(removing);
        if left == 0 {
            return Err(Rejection(
                "empty_hand",
                "没有可以交出的手牌",
                "请改选仍有手牌的玩家。",
            ));
        }
        if self.protects_last_card() && left <= 1 {
            return Err(Rejection(
                "protected_identity",
                "标准难度下不能变更只剩一张的手牌",
                "混沌难度才允许改动最后一张牌。",
            ));
        }
        Ok(())
    }

    fn ensure_can_spend(&self, actor: &str) -> Result<(), AbiError> {
        let playable = self
            .hand(actor)
            .iter()
            .filter(|card| card.role.can_play())
            .count();
        if self.hand(actor).len() <= 1 || playable == 0 {
            return Err(AbiError::new("cannot_play", "最后一张身份牌不能主动打出"));
        }
        Ok(())
    }

    fn ensure_can_give(&self, actor: &str) -> Result<(), AbiError> {
        if self.protects_last_card() && self.hand(actor).len() <= 1 {
            return Err(AbiError::new(
                "protected_identity",
                "标准难度下不能变更只剩一张的手牌",
            ));
        }
        if self.hand(actor).is_empty() {
            return Err(AbiError::new("empty_hand", "没有可以交出的手牌"));
        }
        Ok(())
    }

    fn take_playable(&mut self, actor: &str, card_id: &str) -> Result<Card, AbiError> {
        let card = self.take_hand(actor, card_id)?;
        if !card.role.can_play() {
            self.hands.get_mut(actor).expect("手牌还在").push(card);
            return Err(AbiError::new("culprit_unplayable", "犯人不能主动打出"));
        }
        if self.hand(actor).is_empty() {
            self.hands.get_mut(actor).expect("手牌还在").push(card);
            return Err(AbiError::new("cannot_play", "必须留下最后一张身份牌"));
        }
        Ok(card)
    }

    fn require_other(&self, actor: &str, target: Option<&str>) -> Result<String, AbiError> {
        let target = self.require_seat(target)?;
        if target == actor {
            return Err(AbiError::new("invalid_target", "不能指定自己"));
        }
        Ok(target)
    }

    fn require_seat(&self, target: Option<&str>) -> Result<String, AbiError> {
        let target = target.ok_or_else(|| AbiError::new("missing_target", "请选择一名玩家"))?;
        if !self.has_seat(target) {
            return Err(AbiError::new("invalid_target", "目标不存在"));
        }
        Ok(target.into())
    }

    fn news_waiters(&self) -> Vec<String> {
        self.seats
            .iter()
            .filter(|seat| {
                let count = self.hand(&seat.actor_id).len();
                count > 1 || (!self.protects_last_card() && count == 1)
            })
            .map(|seat| seat.actor_id.clone())
            .collect()
    }

    /// 当前持麦席位的确定性兜底：优先把点数最低的可打出牌放进调和区。
    pub(super) fn fallback(&self, actor: &str) -> Option<GameAction> {
        if !self.can_act(actor) {
            return None;
        }
        let payload = match self.pending {
            None => {
                let card = self
                    .hand(actor)
                    .iter()
                    .filter(|card| card.role.can_play())
                    .min_by_key(|card| card.role.mp())?;
                json!({"card_id": card.id})
            }
            Some(Pending::Pretend { .. }) => json!({"yes": false}),
            Some(Pending::Infected { .. }) => return Some(action("skip", json!({}))),
            Some(Pending::Aim { ref card_id, .. }) => {
                let role = self
                    .hand(actor)
                    .iter()
                    .find(|card| card.id == card_id.as_str())
                    .map(|card| card.role);
                let target = self
                    .seats
                    .iter()
                    .find(|seat| seat.actor_id != actor)
                    .map(|seat| seat.actor_id.clone());
                let give = self
                    .hand(actor)
                    .iter()
                    .find(|card| card.id != card_id.as_str())
                    .map(|card| card.id.clone());
                let mut payload = Map::new();
                match role {
                    Some(Role::Home) => {
                        let Some(give_id) = give else { return None };
                        payload.insert("give_id".into(), json!(give_id));
                        payload.insert("slot".into(), json!(0));
                    }
                    Some(Role::Health) => {
                        payload.insert("slot".into(), json!(0));
                    }
                    Some(Role::ClassRep) => {
                        let (Some(target_id), Some(give_id)) = (target, give) else {
                            return None;
                        };
                        payload.insert("target_id".into(), json!(target_id));
                        payload.insert("give_id".into(), json!(give_id));
                    }
                    _ => {
                        let Some(target_id) = target else { return None };
                        payload.insert("target_id".into(), json!(target_id));
                    }
                }
                return Some(action("aim", Value::Object(payload)));
            }
            Some(_) => {
                let card = self.hand(actor).iter().min_by_key(|card| card.role.mp())?;
                json!({"card_id": card.id})
            }
        };
        let kind = match (&self.stage, &self.pending) {
            (_, None) => "harmony",
            (_, Some(Pending::Pretend { .. })) => "pretend",
            (_, Some(Pending::News { .. })) => "pass_card",
            _ => "answer",
        };
        Some(action(kind, payload))
    }
}

fn action(kind: &str, payload: Value) -> GameAction {
    GameAction {
        action_type: kind.into(),
        payload,
        client_req_id: None,
        expected_phase_seq: None,
    }
}

fn text<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str, Rejection> {
    object.get(key).and_then(Value::as_str).ok_or(Rejection(
        "missing_field",
        "缺少必要字段",
        "请补齐卡牌或目标。",
    ))
}

fn optional_text(object: &Map<String, Value>, key: &str) -> Option<String> {
    object.get(key).and_then(Value::as_str).map(String::from)
}

fn number(object: &Map<String, Value>, key: &str) -> Option<usize> {
    object
        .get(key)
        .and_then(Value::as_u64)
        .map(|value| value as usize)
}

fn bool_field(object: &Map<String, Value>, key: &str) -> Result<bool, Rejection> {
    object.get(key).and_then(Value::as_bool).ok_or(Rejection(
        "missing_field",
        "请选择是否假扮",
        "提交 yes: true 或 false。",
    ))
}
