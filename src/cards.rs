//! 《冰冷的她醒来之前》角色牌与人数牌库
//!
//! 职责：
//!   1. 定义 13 种角色的能力值、优先顺、胜利条件与公开图片键。
//!   2. 按 3 到 6 人给出与原牌组一致的张数和每人手牌数。

use alloc::{format, string::String, vec::Vec};
use serde::{Deserialize, Serialize};

/// 一种角色牌。枚举顺序与牌表序号一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Role {
    Alien,
    Infected,
    Culprit,
    Accomplice,
    Council,
    ClassRep,
    Genius,
    Discipline,
    Library,
    Health,
    Lady,
    News,
    Home,
}

impl Role {
    pub(super) const ALL: [Self; 13] = [
        Self::Alien,
        Self::Infected,
        Self::Culprit,
        Self::Accomplice,
        Self::Council,
        Self::ClassRep,
        Self::Genius,
        Self::Discipline,
        Self::Library,
        Self::Health,
        Self::Lady,
        Self::News,
        Self::Home,
    ];

    /// 私有手牌和查验记录使用牌表序号，实体编号只用于定位具体手牌。
    pub(super) const fn number(self) -> u8 {
        self as u8 + 1
    }

    /// 左上角掌印里的能力值，调和与监禁都用它。
    pub(super) const fn mp(self) -> i32 {
        match self {
            Self::Alien => -1,
            Self::Infected | Self::Culprit | Self::Accomplice | Self::Home => 0,
            Self::Council => 3,
            Self::ClassRep | Self::Genius => 2,
            _ => 1,
        }
    }

    /// 结算优先顺，数字小的先判定。
    pub(super) const fn priority(self) -> u8 {
        match self {
            Self::Alien => 1,
            Self::Infected => 2,
            Self::Culprit | Self::Accomplice => 3,
            Self::Home => 5,
            _ => 4,
        }
    }

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Alien => "宇宙人",
            Self::Infected => "感染者",
            Self::Culprit => "犯人",
            Self::Accomplice => "共犯",
            Self::Council => "学生会长",
            Self::ClassRep => "学级委员",
            Self::Genius => "秀才",
            Self::Discipline => "风纪委员",
            Self::Library => "图书委员",
            Self::Health => "保健委员",
            Self::Lady => "大小姐",
            Self::News => "新闻部",
            Self::Home => "归宅部",
        }
    }

    pub(super) const fn asset_id(self) -> &'static str {
        match self {
            Self::Alien => "alien",
            Self::Infected => "infected",
            Self::Culprit => "culprit",
            Self::Accomplice => "accomplice",
            Self::Council => "council",
            Self::ClassRep => "class_rep",
            Self::Genius => "genius",
            Self::Discipline => "discipline",
            Self::Library => "library",
            Self::Health => "health",
            Self::Lady => "lady",
            Self::News => "news",
            Self::Home => "home",
        }
    }

    pub(super) const fn effect(self) -> &'static str {
        match self {
            Self::Alien => "打出时没有效果。秀才发动时，若你仍持有此卡，可以假扮犯人。",
            Self::Infected => "你的下一回合开始时，若此卡仍正面留在你面前，可以从调和区拿一张牌。",
            Self::Culprit => "不能主动打出，也不能背面放到调和区或用来质疑。",
            Self::Accomplice => "把自己面前的一张质疑牌移到另一名玩家面前。",
            Self::Council => "游戏开始时，持有此卡的玩家先手，并公开宣告。",
            Self::ClassRep => "指定一名玩家，双方各选一张手牌，背面交给对方。",
            Self::Genius => "持有犯人的玩家必须向你暗中打出「舌头」。持有宇宙人的玩家可以跟着假扮。",
            Self::Discipline => "查看一名玩家的全部手牌。",
            Self::Library => "查看调和区的全部卡牌。",
            Self::Health => "收回另一名玩家已经打出的一张牌，但不能收回保健委员。",
            Self::Lady => "随机拿取一名玩家的一张手牌，再交还给他一张。",
            Self::News => "每位还能交出牌的玩家选一张手牌，交给左手边的玩家。",
            Self::Home => "用一张手牌交换调和区里的一张牌。",
        }
    }

    /// 犯人不能以正面、调和或质疑的方式主动打出。
    pub(super) const fn can_play(self) -> bool {
        !matches!(self, Self::Culprit)
    }

    /// 按中文角色名反查枚举值，供演出脚本映射公开素材键。
    pub(super) fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.name() == name)
    }
}

/// 带实例编号的一张牌。编号只出现在持有者与授权复盘的视图里。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Card {
    pub(super) id: String,
    pub(super) role: Role,
}

/// 每人起始手牌张数。
pub(super) const fn hand_size(players: usize) -> usize {
    match players {
        3 | 4 => 6,
        5 => 5,
        _ => 4,
    }
}

/// 调和区能力值需要达到的总数。三人 9、四人 8、五人 7、六人 6。
pub(super) const fn harmony_need(players: usize) -> i32 {
    match players {
        3 => 9,
        4 => 8,
        5 => 7,
        _ => 6,
    }
}

/// 按人数生成未洗牌的牌库，张数与原牌组一致。
pub(super) fn build_deck(players: usize) -> Vec<Card> {
    let copies: [usize; 13] = match players {
        3 => [1, 1, 1, 0, 1, 2, 1, 1, 2, 2, 2, 2, 2],
        5 => [1, 1, 1, 1, 1, 2, 2, 2, 3, 2, 3, 3, 3],
        _ => [1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 3, 3, 3],
    };
    let mut deck = Vec::new();
    let mut serial = 0_u16;
    for (role, count) in Role::ALL.into_iter().zip(copies) {
        for _ in 0..count {
            serial += 1;
            deck.push(Card {
                id: format!("s{serial:02}"),
                role,
            });
        }
    }
    deck
}
