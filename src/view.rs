//! 权限投影与牌桌指令
//!
//! 职责：
//!   1. 只把当前查看者的手牌、查验和已知调和牌放进私有视图。
//!   2. 用通用牌桌显示席位、正面出牌、调和区与质疑数量。

use alloc::{collections::BTreeMap, format, string::String, vec, vec::Vec};
use plugin_sdk::abi::*;
use serde_json::{Value, json};

use super::{
    cards::{Card, Role, harmony_need},
    state::{Board, Pending, Stage},
};

impl Board {
    pub(super) fn project(&self, viewer: ViewerContext) -> ProjectedView {
        let mine = viewer.access == ViewerAccess::Player && self.has_seat(&viewer.viewer_id);
        let god = matches!(
            viewer.access,
            ViewerAccess::GameMaster
                | ViewerAccess::AuthorizedSpectator
                | ViewerAccess::AuthorizedReplay
        );
        let mut actions = Vec::new();
        let mut ui = Vec::new();
        if mine && self.can_act(&viewer.viewer_id) {
            self.offer(&viewer.viewer_id, &mut actions, &mut ui);
        }
        ui.push(self.table(&viewer, mine));
        if mine || god {
            ui.push(UiDirective::SecretDrawer {
                entries: if god {
                    self.god_secrets()
                } else {
                    self.secrets(&viewer.viewer_id)
                },
                press_to_reveal: !god,
            });
        }
        let viewer_id = viewer.viewer_id;
        // 旁观者仍看到原来的回合；扣牌者本人已交牌，不能再提示其行动。
        let active_speaker_id = match &self.pending {
            Some(Pending::Pretend { actor_id, source_id, .. }) if !mine || actor_id != &viewer_id => {
                (!mine || source_id != &viewer_id).then(|| source_id.clone())
            }
            _ => self.phase().active_speaker_id,
        };
        ProjectedView {
            room_id: self.room_id.clone(),
            viewer_id: viewer_id.clone(),
            phase: self.stage.id().into(),
            phase_seq: 0,
            round_num: 1,
            floor_mode: FloorMode::Sequential,
            active_speaker_id,
            players: self.seats.clone(),
            public_state: self.public_state(),
            private_state: if mine {
                self.private_state(&viewer_id)
            } else if god {
                self.god_private()
            } else {
                json!({})
            },
            allowed_actions: actions,
            ui_directives: ui,
        }
    }

    fn offer(&self, actor: &str, actions: &mut Vec<AllowedAction>, ui: &mut Vec<UiDirective>) {
        match &self.pending {
            None => {
                let cards: Vec<_> = self
                    .hand(actor)
                    .iter()
                    .filter(|card| card.role.can_play())
                    .collect();
                if cards.is_empty() || self.hand(actor).len() <= 1 {
                    return;
                }
                let ids: Vec<Value> = cards.iter().map(|card| json!(card.id)).collect();
                actions.push(schema(
                    "harmony",
                    "放入调和区",
                    &["card_id"],
                    json!({"card_id": {"title": "背面放入调和区的手牌", "type": "string", "enum": ids}}),
                ));
                let targets: Vec<Value> =
                    self.seats.iter().map(|seat| json!(seat.actor_id)).collect();
                actions.push(schema(
                    "doubt",
                    "提出质疑",
                    &["card_id", "target_id"],
                    json!({
                        "card_id": {"title": "用来质疑的手牌", "type": "string", "enum": ids},
                        "target_id": {"title": "被质疑的玩家", "type": "string", "enum": targets}
                    }),
                ));
                actions.push(schema(
                    "face",
                    "正面出牌",
                    &["card_id"],
                    json!({"card_id": {"title": "正面打出的手牌", "type": "string", "enum": ids}}),
                ));
            }
            Some(Pending::Aim { actor_id, card_id }) => {
                if actor == actor_id {
                    self.offer_aim(actor, card_id, actions, ui);
                }
            }
            Some(Pending::Exchange { .. }) | Some(Pending::ReturnCard { .. }) => {
                let ids: Vec<Value> = self.hand(actor).iter().map(|card| json!(card.id)).collect();
                actions.push(schema(
                    "answer",
                    "交出一张手牌",
                    &["card_id"],
                    json!({"card_id": {"title": "交出的手牌", "type": "string", "enum": ids}}),
                ));
            }
            Some(Pending::News { .. }) => {
                let ids: Vec<Value> = self.hand(actor).iter().map(|card| json!(card.id)).collect();
                actions.push(schema(
                    "pass_card",
                    "传给左手边",
                    &["card_id"],
                    json!({"card_id": {"title": "传出的手牌", "type": "string", "enum": ids}}),
                ));
            }
            Some(Pending::Pretend { .. }) => actions.push(schema(
                "pretend",
                "是否假扮犯人",
                &["yes"],
                json!({"yes": {"title": "假扮犯人", "type": "boolean"}}),
            )),
            Some(Pending::Infected { .. }) => {
                actions.push(schema(
                    "take_harmony",
                    "从调和区拿牌",
                    &["slot"],
                    json!({"slot": {"title": "调和区位置，从 0 开始", "type": "integer", "minimum": 0, "enum": (0..self.harmony.len()).map(|slot| slot as u64).collect::<Vec<_>>()}}),
                ));
                actions.push(schema("skip", "不拿牌", &[], json!({})));
            }
        }
    }

    fn table(&self, viewer: &ViewerContext, mine: bool) -> UiDirective {
        let over = self.stage == Stage::Over;
        let winners = self
            .outcome
            .as_ref()
            .map(|item| item.winner_ids.clone())
            .unwrap_or_default();
        let jailed = if over {
            self.outcome
                .as_ref()
                .map(|item| item.imprisoned.clone())
                .unwrap_or_else(|| self.imprisoned())
        } else {
            Vec::new()
        };
        let seats = self
            .seats
            .iter()
            .map(|seat| {
                let hand = self.hand(&seat.actor_id);
                let doubt_cards = self
                    .doubts
                    .get(&seat.actor_id)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let mut badges = Vec::new();
                if self.council_id.as_deref() == Some(seat.actor_id.as_str()) {
                    badges.push(TableBadge {
                        label: "学生会长".into(),
                        tone: BadgeTone::Accent,
                    });
                }
                if mine
                    && self
                        .tongues
                        .get(&viewer.viewer_id)
                        .is_some_and(|seen| seen.contains(&seat.actor_id))
                {
                    badges.push(TableBadge {
                        label: "舌头".into(),
                        tone: BadgeTone::Neutral,
                    });
                }
                if !doubt_cards.is_empty() && !over {
                    badges.push(TableBadge {
                        label: format!("质疑 {}", doubt_cards.len()),
                        tone: BadgeTone::Accent,
                    });
                }
                if over && winners.iter().any(|id| id == &seat.actor_id) {
                    badges.push(TableBadge {
                        label: "获胜".into(),
                        tone: BadgeTone::Success,
                    });
                }
                if jailed.iter().any(|id| id == &seat.actor_id) {
                    badges.push(TableBadge {
                        label: "监禁".into(),
                        tone: BadgeTone::Danger,
                    });
                }
                let mut shown = Vec::new();
                if over {
                    for (index, card) in hand.iter().enumerate() {
                        let mut item = face_card(card.role, Some("身份".into()), None);
                        item.instance_id = Some(format!("showdown:{}:{index}", seat.actor_id));
                        shown.push(item);
                    }
                    for card in doubt_cards {
                        shown.push(face_card(card.role, Some("质疑".into()), None));
                    }
                }
                let visible_count = if mine && viewer.viewer_id == seat.actor_id {
                    hand.len()
                } else {
                    self.public_hand_count(&seat.actor_id)
                };
                let status = if over {
                    match self.identity(&seat.actor_id) {
                        Some(role) => format!("身份 {}", role.name()),
                        None => "没有身份牌".into(),
                    }
                } else {
                    format!("手牌 {visible_count}")
                };
                TableSeat {
                    actor_id: seat.actor_id.clone(),
                    status,
                    badges,
                    dimmed: false,
                    concealed: if over || (mine && viewer.viewer_id == seat.actor_id) {
                        0
                    } else {
                        visible_count as u32
                    },
                    back_asset: Some("back".into()),
                    token_asset: None,
                    shown,
                    tokens: None,
                }
            })
            .collect();
        let hand = self.hand(&viewer.viewer_id);
        let playing = mine
            && self.stage == Stage::Play
            && self.pending.is_none()
            && self.can_act(&viewer.viewer_id)
            && hand.len() > 1
            && hand.iter().any(|card| card.role.can_play());
        let harmony_cards = if over {
            self.harmony
                .iter()
                .map(|card| face_card(card.role, None, None))
                .collect()
        } else if self.harmony.is_empty() {
            Vec::new()
        } else {
            vec![back_card("调和区")]
        };
        let mut zones = vec![TableZone {
            id: "harmony".into(),
            slot: TableSlot::Pile,
            label: if over {
                "调和区公开".into()
            } else {
                "调和区".into()
            },
            drops: playing.then(|| vec![play_drop("harmony", "放入调和区")]),
            when_field: None,
            count: Some(self.harmony.len() as u32),
            order_field: None,
            cards: harmony_cards,
            tokens: None,
        }];
        let reclaiming = match &self.pending {
            Some(Pending::Aim { actor_id, card_id })
                if mine
                    && viewer.viewer_id == *actor_id
                    && self.role_of(card_id) == Some(Role::Health) =>
            {
                true
            }
            _ => false,
        };
        let reclaimable = self.reclaimable_slots(&viewer.viewer_id);
        let played_cards: Vec<TableCard> = self
            .face_up
            .iter()
            .enumerate()
            .map(|(index, played)| {
                let slot = reclaimable.iter().position(|item| *item == index);
                let pick = slot.filter(|_| reclaiming).map(|slot| TablePick {
                    action_type: "aim".into(),
                    field: "slot".into(),
                    value: json!(slot),
                    requires: Vec::new(),
                    target_ids: Vec::new(),
                    primary: true,
                    await_drop: None,
                    hint: None,
                    confirm: Some(true),
                });
                let mut card = face_card(
                    played.card.role,
                    Some(format!("{}打出", self.seat_name(&played.actor_id))),
                    pick,
                );
                card.instance_id = Some(format!("face:{index}"));
                card
            })
            .collect();
        if playing || !played_cards.is_empty() {
            zones.push(TableZone {
                id: "played".into(),
                slot: TableSlot::Center,
                label: "出牌区".into(),
                drops: playing.then(|| {
                    vec![
                        play_drop("face", "正面打出"),
                        TableDrop {
                            target_field: Some("target_id".into()),
                            target_ids: Some(
                                self.seats
                                    .iter()
                                    .map(|seat| seat.actor_id.clone())
                                    .collect(),
                            ),
                            ..play_drop("doubt", "提出质疑")
                        },
                    ]
                }),
                when_field: None,
                count: None,
                order_field: None,
                cards: played_cards,
                tokens: None,
            });
        }
        if mine && !over {
            let kind = self.hand_action().filter(|action| {
                self.can_act(&viewer.viewer_id) && (*action != "harmony" || playing)
            });
            let aimed = self.aimed_card();
            let cards = hand
                .iter()
                .map(|card| {
                    let pick = kind
                        .filter(|_| {
                            Some(card.id.as_str()) != aimed
                                && (card.role.can_play() || kind != Some("harmony"))
                        })
                        .map(|action_type| {
                            let (field, requires, target_ids) = match action_type {
                                "aim"
                                    if self
                                        .role_of(aimed.unwrap_or(""))
                                        .is_some_and(|role| role == Role::Home) =>
                                {
                                    ("give_id", vec!["slot".into()], Vec::new())
                                }
                                "aim" => (
                                    "give_id",
                                    vec!["target_id".into()],
                                    self.other_ids(&viewer.viewer_id),
                                ),
                                _ => ("card_id", Vec::new(), Vec::new()),
                            };
                            TablePick {
                                action_type: action_type.into(),
                                field: field.into(),
                                value: json!(card.id),
                                requires,
                                target_ids,
                                primary: true,
                                await_drop: (action_type == "harmony").then_some(true),
                                hint: (action_type == "harmony").then(|| {
                                    "点调和区放入，点一名玩家提出质疑，或点出牌区正面打出".into()
                                }),
                                confirm: Some(true),
                            }
                        });
                    let mut table_card = face_card(card.role, None, pick);
                    table_card.instance_id = Some(card.id.clone());
                    table_card
                })
                .collect();
            zones.push(TableZone {
                id: "hand".into(),
                slot: TableSlot::Hand,
                label: "你的手牌".into(),
                drops: None,
                when_field: None,
                count: None,
                order_field: None,
                cards,
                tokens: None,
            });
        }
        if mine && self.can_act(&viewer.viewer_id) {
            if matches!(self.pending, Some(Pending::Pretend { .. })) {
                zones.push(choice_zone(
                    "yes",
                    "是否假扮",
                    vec![
                        choice("culprit", "假扮犯人", true),
                        choice("alien", "不假扮", false),
                    ],
                ));
            }
            if let Some(Pending::Aim { actor_id, card_id }) = &self.pending {
                if actor_id == &viewer.viewer_id && self.role_of(card_id) == Some(Role::Home) {
                    zones.push(TableZone {
                        id: "harmony-slot".into(),
                        slot: TableSlot::Choices,
                        label: "调和区位置".into(),
                        drops: None,
                        when_field: Some("slot".into()),
                        count: None,
                        order_field: None,
                        cards: (0..self.harmony.len())
                            .map(|slot| TableCard {
                                instance_id: None,
                                asset_id: "back".into(),
                                alt: format!("调和区第 {} 张", slot + 1),
                                caption: Some(format!("{}", slot + 1)),
                                detail: None,
                                detail_placement: None,
                                face_down: true,
                                pick: Some(TablePick {
                                    action_type: "aim".into(),
                                    field: "slot".into(),
                                    value: json!(slot),
                                    requires: Vec::new(),
                                    target_ids: Vec::new(),
                                    primary: false,
                                    await_drop: None,
                                    hint: None,
                                    confirm: Some(true),
                                }),
                            })
                            .collect(),
                        tokens: None,
                    });
                }
            }
            if matches!(self.pending, Some(Pending::Infected { .. })) {
                let cards = (0..self.harmony.len())
                    .map(|slot| TableCard {
                        instance_id: None,
                        asset_id: "back".into(),
                        alt: format!("第{}张", slot + 1),
                        caption: None,
                        detail: None,
                        detail_placement: None,
                        face_down: true,
                        pick: Some(TablePick {
                            action_type: "take_harmony".into(),
                            field: "slot".into(),
                            value: json!(slot),
                            requires: Vec::new(),
                            target_ids: Vec::new(),
                            primary: true,
                            await_drop: None,
                            hint: None,
                            confirm: Some(true),
                        }),
                    })
                    .collect();
                zones.push(TableZone {
                    id: "take".into(),
                    slot: TableSlot::Choices,
                    label: "从调和区拿一张".into(),
                    drops: None,
                    when_field: None,
                    count: None,
                    order_field: None,
                    cards,
                    tokens: None,
                });
            }
        }
        UiDirective::TableScene {
            center_note: None,
            seats,
            zones,
        }
    }

    fn hand_action(&self) -> Option<&'static str> {
        match &self.pending {
            None if self.stage == Stage::Play => Some("harmony"),
            Some(Pending::Aim { card_id, .. })
                if matches!(self.role_of(card_id), Some(Role::ClassRep | Role::Home)) =>
            {
                Some("aim")
            }
            Some(Pending::Exchange { .. }) | Some(Pending::ReturnCard { .. }) => Some("answer"),
            Some(Pending::News { .. }) => Some("pass_card"),
            _ => None,
        }
    }

    fn aimed_card(&self) -> Option<&str> {
        match &self.pending {
            Some(Pending::Aim { card_id, .. }) => Some(card_id),
            _ => None,
        }
    }

    fn role_of(&self, card_id: &str) -> Option<Role> {
        self.hands
            .values()
            .flatten()
            .find(|card| card.id == card_id)
            .map(|card| card.role)
    }

    fn other_ids(&self, actor: &str) -> Vec<String> {
        self.seats
            .iter()
            .filter(|seat| seat.actor_id != actor)
            .map(|seat| seat.actor_id.clone())
            .collect()
    }

    fn offer_aim(
        &self,
        actor: &str,
        card_id: &str,
        actions: &mut Vec<AllowedAction>,
        ui: &mut Vec<UiDirective>,
    ) {
        let Some(role) = self.role_of(card_id) else {
            return;
        };
        let targets: Vec<Value> = self.other_ids(actor).iter().map(|id| json!(id)).collect();
        let gives: Vec<Value> = self
            .hand(actor)
            .iter()
            .filter(|card| card.id != card_id)
            .map(|card| json!(card.id))
            .collect();
        match role {
            Role::ClassRep => {
                actions.push(schema(
                    "aim",
                    "完成学级委员",
                    &["target_id", "give_id"],
                    json!({
                        "target_id": {"title": "交换对象", "type": "string", "enum": targets},
                        "give_id": {"title": "交出的手牌", "type": "string", "enum": gives}
                    }),
                ));
                ui.push(UiDirective::TargetSelector {
                    action_type: "aim".into(),
                    target_ids: self.other_ids(actor),
                    min_targets: 1,
                    max_targets: 1,
                    confirm: true,
                });
            }
            Role::Home => {
                let slots: Vec<u64> = (0..self.harmony.len() as u64).collect();
                actions.push(schema(
                    "aim",
                    "完成归宅部",
                    &["give_id", "slot"],
                    json!({
                        "give_id": {"title": "换出的手牌", "type": "string", "enum": gives},
                        "slot": {"title": "调和区位置", "type": "integer", "enum": slots}
                    }),
                ));
            }
            Role::Health => {
                let slots: Vec<u64> = (0..self.reclaimable_slots(actor).len() as u64).collect();
                actions.push(schema(
                    "aim",
                    "收回这张牌",
                    &["slot"],
                    json!({"slot": {"title": "要收回的打出牌", "type": "integer", "enum": slots}}),
                ));
            }
            Role::Lady | Role::Discipline | Role::Accomplice => {
                actions.push(schema(
                    "aim",
                    &format!("完成{}", role.name()),
                    &["target_id"],
                    json!({"target_id": {"title": "目标玩家", "type": "string", "enum": targets}}),
                ));
                ui.push(UiDirective::TargetSelector {
                    action_type: "aim".into(),
                    target_ids: self.other_ids(actor),
                    min_targets: 1,
                    max_targets: 1,
                    confirm: true,
                });
            }
            _ => {}
        }
    }

    /// 从公开事实构造摘要。旧存档的内部说明也不能进入旁观投影或模型的公开上下文。
    fn public_summary(&self) -> String {
        match self.stage {
            Stage::Over => self.outcome.as_ref().map(|result| result.summary.clone())
                .unwrap_or_else(|| "本局已结束。".into()),
            Stage::Play => match &self.pending {
                Some(Pending::Exchange { .. }) => "正在交换手牌。".into(),
                Some(Pending::ReturnCard { .. }) => "正在交还手牌。".into(),
                Some(Pending::News { .. }) => "正在依次传牌。".into(),
                Some(Pending::Infected { .. }) => "正在结算感染者。".into(),
                Some(Pending::Pretend { source_id, .. }) => format!("轮到{}出牌。", self.seat_name(source_id)),
                Some(Pending::Aim { .. }) | None => format!("轮到{}出牌。", self.seat_name(&self.active)),
            },
        }
    }

    /// 秀才翻开前，公开手牌数仍包含暂扣的牌，避免暴露假扮时机。
    fn public_hand_count(&self, actor: &str) -> usize {
        let hidden = matches!(&self.pending, Some(Pending::Pretend { source_id, .. }) if source_id == actor);
        self.hand(actor).len() + usize::from(hidden)
    }

    /// 公开投影：对等提供各席手牌数与公开局面，省略视觉键、重复角色表与常态空壳字段。
    fn public_state(&self) -> Value {
        let mut public = serde_json::Map::new();
        public.insert("summary".into(), json!(self.public_summary()));
        if let Some(difficulty) = self.difficulty {
            public.insert(
                "difficulty".into(),
                json!(match difficulty {
                    super::state::Difficulty::Standard => "standard",
                    super::state::Difficulty::Chaos => "chaos",
                }),
            );
        }
        public.insert(
            "harmony_need".into(),
            json!(harmony_need(self.player_count())),
        );
        public.insert("harmony_count".into(), json!(self.harmony.len()));
        if self.stage == Stage::Play {
            let hand_counts: BTreeMap<&str, usize> = self
                .seats
                .iter()
                .map(|seat| (seat.actor_id.as_str(), self.public_hand_count(&seat.actor_id)))
                .collect();
            public.insert("hand_counts".into(), json!(hand_counts));
        }
        if let Some(council_id) = &self.council_id {
            public.insert("council_id".into(), json!(council_id));
        }
        if !self.face_up.is_empty() {
            public.insert(
                "face_up".into(),
                json!(
                    self.face_up
                        .iter()
                        .map(|played| json!({
                            "actor_id": played.actor_id,
                            "role": played.card.role.name(),
                        }))
                        .collect::<Vec<_>>()
                ),
            );
        }
        let doubt_counts: BTreeMap<&str, usize> = self
            .seats
            .iter()
            .filter_map(|seat| {
                let count = self.doubts.get(&seat.actor_id).map(Vec::len).unwrap_or(0);
                (count > 0).then_some((seat.actor_id.as_str(), count))
            })
            .collect();
        if !doubt_counts.is_empty() {
            public.insert("doubt_counts".into(), json!(doubt_counts));
        }
        if let Some(item) = &self.outcome {
            public.insert(
                "outcome".into(),
                json!({
                    "harmony_ok": item.harmony_ok,
                    "harmony_total": item.harmony_total,
                    "imprisoned": item.imprisoned,
                    "winner_ids": item.winner_ids,
                    "summary": item.summary,
                }),
            );
        }
        Value::Object(public)
    }

    /// 私有投影：仅包含当前玩家已持有的手牌与已触发的私密查验记录，省略空列表。
    fn private_state(&self, actor: &str) -> Value {
        let mut private = serde_json::Map::new();
        let hand: Vec<_> = self
            .hand(actor)
            .iter()
            .map(|card| {
                json!({
                    "card_id": card.id,
                    "role_no": card.role.number(),
                    "mp": card.role.mp()
                })
            })
            .collect();
        if !hand.is_empty() {
            private.insert("hand".into(), Value::Array(hand));
        }
        let harmony: Vec<_> = self
            .known_harmony_cards(actor)
            .map(|(slot, card)| {
                json!({
                    "slot": slot,
                    "role_no": card.role.number(),
                    "mp": card.role.mp()
                })
            })
            .collect();
        if self.pending.is_some() && self.can_act(actor) {
            private.insert("action_hint".into(), json!(self.note));
        }
        if !harmony.is_empty() {
            private.insert("known_harmony".into(), Value::Array(harmony));
        }
        let tongues: Vec<_> = self
            .tongues
            .get(actor)
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        if !tongues.is_empty() {
            private.insert("tongues".into(), json!(tongues));
        }
        let peeks: Vec<_> = self
            .peeks
            .get(actor)
            .into_iter()
            .flatten()
            .map(|(id, role)| {
                json!({
                    "target_id": id,
                    "role_no": role.number()
                })
            })
            .collect();
        if !peeks.is_empty() {
            private.insert("peeks".into(), Value::Array(peeks));
        }
        Value::Object(private)
    }

    fn god_private(&self) -> Value {
        let hands: Vec<_> = self
            .seats
            .iter()
            .map(|seat| {
                json!({
                    "actor_id": seat.actor_id,
                    "cards": self.hand(&seat.actor_id).iter().map(|card| json!({
                        "card_id": card.id,
                        "role": card.role.name()
                    })).collect::<Vec<_>>()
                })
            })
            .collect();
        json!({
            "hands": hands,
            "harmony": self.harmony.iter().map(|card| json!({"card_id": card.id, "role": card.role.name()})).collect::<Vec<_>>(),
            "tongues": self.tongues,
        })
    }

    fn known_harmony_cards(&self, actor: &str) -> impl Iterator<Item = (usize, &Card)> {
        let known = self.known_harmony.get(actor);
        self.harmony
            .iter()
            .enumerate()
            .filter(move |(_, card)| known.is_some_and(|ids| ids.contains(&card.id)))
    }

    fn secrets(&self, actor: &str) -> Vec<SecretEntry> {
        let mut entries: Vec<_> = self
            .peeks
            .get(actor)
            .into_iter()
            .flatten()
            .map(|(target, role)| {
                secret_card(format!("窥视记录 · {}", self.seat_name(target)), *role)
            })
            .collect();
        if let Some(seen) = self.tongues.get(actor) {
            entries.extend(seen.iter().map(|target| {
                secret_card(
                    format!("秀才观察 · {}", self.seat_name(target)),
                    Role::Culprit,
                )
            }));
        }
        if self.stage != Stage::Over {
            entries.extend(self.known_harmony_cards(actor).map(|(slot, card)| {
                secret_card(format!("已知调和牌 · 第 {} 张", slot + 1), card.role)
            }));
        }
        entries
    }

    fn god_secrets(&self) -> Vec<SecretEntry> {
        let mut entries = Vec::new();
        for seat in &self.seats {
            entries.extend(
                self.hand(&seat.actor_id)
                    .iter()
                    .map(|card| secret_card(format!("{} · 手牌", seat.display_name), card.role)),
            );
            entries.extend(
                self.doubts
                    .get(&seat.actor_id)
                    .into_iter()
                    .flatten()
                    .map(|card| secret_card(format!("{} · 质疑牌", seat.display_name), card.role)),
            );
        }
        for (observer, targets) in &self.tongues {
            for target in targets {
                entries.push(SecretEntry {
                    label: format!("秀才观察 · {}", self.seat_name(observer)),
                    content: format!(
                        "看到 {} 打出「舌头」，亮出{}",
                        self.seat_name(target),
                        Role::Culprit.name()
                    ),
                    asset_id: Some(Role::Culprit.asset_id().into()),
                });
            }
        }
        entries.extend(
            self.harmony
                .iter()
                .enumerate()
                .map(|(slot, card)| secret_card(format!("调和区 · 第 {} 张", slot + 1), card.role)),
        );
        entries
    }
}

fn schema(kind: &str, label: &str, required: &[&str], properties: Value) -> AllowedAction {
    AllowedAction {
        action_type: kind.into(),
        label: label.into(),
        payload_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": required,
            "properties": properties
        }),
    }
}

fn face_card(role: Role, caption: Option<String>, pick: Option<TablePick>) -> TableCard {
    TableCard {
        instance_id: None,
        asset_id: role.asset_id().into(),
        alt: format!("{} {}", role.mp(), role.name()),
        caption,
        detail: Some(role.effect().into()),
        detail_placement: None,
        face_down: false,
        pick,
    }
}

fn secret_card(label: String, role: Role) -> SecretEntry {
    SecretEntry {
        label,
        content: format!("{}（能力值 {}）", role.name(), role.mp()),
        asset_id: Some(role.asset_id().into()),
    }
}

fn back_card(alt: &str) -> TableCard {
    TableCard {
        instance_id: None,
        asset_id: "back".into(),
        alt: alt.into(),
        caption: None,
        detail: None,
        detail_placement: None,
        face_down: true,
        pick: None,
    }
}

/// 声明可接收已选手牌的动作落点。
fn play_drop(action_type: &str, label: &str) -> TableDrop {
    TableDrop {
        action_type: action_type.into(),
        carry_from_field: "card_id".into(),
        label: label.into(),
        target_field: None,
        target_ids: None,
        confirm: Some(true),
    }
}

fn choice(asset: &str, alt: &str, value: impl Into<Value>) -> TableCard {
    TableCard {
        instance_id: None,
        asset_id: asset.into(),
        alt: alt.into(),
        caption: Some(alt.into()),
        detail: None,
        detail_placement: None,
        face_down: false,
        pick: Some(TablePick {
            action_type: "pretend".into(),
            field: "yes".into(),
            value: value.into(),
            requires: Vec::new(),
            target_ids: Vec::new(),
            primary: true,
            await_drop: None,
            hint: None,
            confirm: Some(true),
        }),
    }
}

fn choice_zone(id: &str, label: &str, cards: Vec<TableCard>) -> TableZone {
    TableZone {
        id: id.into(),
        slot: TableSlot::Choices,
        label: label.into(),
        drops: None,
        when_field: None,
        count: None,
        order_field: None,
        cards,
        tokens: None,
    }
}
