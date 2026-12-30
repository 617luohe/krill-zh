//! Localized UI strings scoped to `krill-bots-ui` (`D-01`, `D-05`).

use crate::i18n::Language;

#[derive(Clone, Copy, Debug)]
pub struct BotCopy {
    ko: &'static str,
    en: &'static str,
    zh: &'static str,
}

impl BotCopy {
    pub fn get(self) -> &'static str {
        self.in_language(crate::i18n::language())
    }

    #[must_use]
    pub const fn in_language(self, language: Language) -> &'static str {
        match language {
            Language::Ko => self.ko,
            Language::En => self.en,
            Language::Zh => self.zh,
        }
    }

    /// All translations, for reading back text another run or device may have written.
    #[must_use]
    pub const fn variants(self) -> [&'static str; 3] {
        [self.ko, self.en, self.zh]
    }
}

pub(super) const SCHEDULE_TZ_PLACEHOLDER: BotCopy = BotCopy {
    ko: "시간대 (선택, 예: Asia/Seoul)",
    en: "Timezone (optional, e.g. Asia/Seoul)",
    zh: "时区（可选，例如 Asia/Shanghai）",
};

pub(super) const SCHEDULE_TZ_LOCAL: BotCopy = BotCopy {
    ko: "로컬 시간대",
    en: "Local",
    zh: "本地",
};

pub(super) const SCHEDULE_EDIT_HEADING: BotCopy = BotCopy {
    ko: "스케줄 편집",
    en: "Edit schedule",
    zh: "编辑计划",
};

pub(super) const RUNTIME_RESTART_SESSION_BTN: BotCopy = BotCopy {
    ko: "세션 재시작",
    en: "Restart session",
    zh: "重启会话",
};

pub(super) const RUNTIME_SESSION_RESTARTED_NOTICE: BotCopy = BotCopy {
    ko: "변경한 모델과 추론 설정으로 세션을 재시작했습니다(대화 유지).",
    en: "Session restarted with updated model and effort (chat history preserved).",
    zh: "已使用更新后的模型和推理强度重启会话（对话记录已保留）。",
};

pub(super) const RUNTIME_LIVE_UPDATED_NOTICE: BotCopy = BotCopy {
    ko: "변경한 모델과 추론 설정을 대화에 바로 반영했습니다.",
    en: "Updated model and effort applied directly to the chat.",
    zh: "已将更新后的模型和推理强度直接应用到当前对话。",
};

pub(super) const RUNTIME_AGENT_SWITCHED_NOTICE: BotCopy = BotCopy {
    ko: "에이전트 변경을 반영했습니다. 기존 대화 기록은 그대로 유지됩니다.",
    en: "Agent updated in place. Existing chat history is preserved.",
    zh: "已直接更新智能体，现有对话记录保持不变。",
};

pub(super) const RUNTIME_SWITCH_STAGED_NOTICE: BotCopy = BotCopy {
    ko: "현재 턴이 끝나면 변경한 설정이 자동으로 반영됩니다.",
    en: "Updated settings will apply automatically after the current turn finishes.",
    zh: "当前轮次结束后将自动应用更新的设置。",
};

pub(super) const RUNTIME_SESSION_RESET_NOTICE: BotCopy = BotCopy {
    ko: "연결된 프로젝트가 변경되어 활성 봇 세션이 초기화되었습니다. 다음 메시지부터 새 설정으로 시작합니다.",
    en: "Linked project changed; the active bot session was reset and will start with the new settings on the next message.",
    zh: "关联项目已更改，当前智能体会话已重置；发送下一条消息时将使用新设置。",
};

/// The open item's workroom card, before its worker changed anything.
pub const WORKROOM_NO_CHANGES: BotCopy = BotCopy {
    ko: "변경된 파일 없음",
    en: "No files changed",
    zh: "没有文件变更",
};

pub const WORKROOM_MORE_FILES: BotCopy = BotCopy {
    ko: "파일 {n}개 더",
    en: "{n} more files",
    zh: "还有 {n} 个文件",
};

pub const ARCHIVE_CHATS_HEADING: BotCopy = BotCopy {
    ko: "지난 채팅 아카이브",
    en: "Past chat archive",
    zh: "历史对话归档",
};

pub const ARCHIVE_READ_ONLY_BADGE: BotCopy = BotCopy {
    ko: "읽기 전용",
    en: "Read-only",
    zh: "只读",
};

pub const ARCHIVE_BACK_BTN: BotCopy = BotCopy {
    ko: "목록으로",
    en: "Back",
    zh: "返回",
};

pub const ARCHIVE_EMPTY: BotCopy = BotCopy {
    ko: "아카이브된 지난 채팅이 없습니다",
    en: "No archived past chats",
    zh: "没有已归档的历史对话",
};

pub const ARCHIVE_LOADING: BotCopy = BotCopy {
    ko: "대화 기록을 불러오는 중…",
    en: "Loading transcript…",
    zh: "正在加载对话记录…",
};

pub const ARCHIVE_NO_MESSAGES: BotCopy = BotCopy {
    ko: "표시할 대화 내용이 없습니다",
    en: "No messages to display",
    zh: "没有可显示的消息",
};

pub const ARCHIVE_LOAD_FAILED: BotCopy = BotCopy {
    ko: "대화 기록을 불러오지 못했습니다",
    en: "Could not load transcript",
    zh: "无法加载对话记录",
};

pub const ARCHIVE_OPEN_READ_ONLY: BotCopy = BotCopy {
    ko: "읽기 전용 아카이브 열기",
    en: "Open read-only archive",
    zh: "打开只读归档",
};

pub const ARCHIVE_YOU_LABEL: BotCopy = BotCopy {
    ko: "나",
    en: "You",
    zh: "我",
};

pub const DIVIDER_CONTEXT_ROLLOVER: BotCopy = BotCopy {
    ko: "대화를 이어가기 위해 컨텍스트를 정리했습니다",
    en: "Context rolled over to continue",
    zh: "已整理上下文以继续对话",
};

pub const DIVIDER_ROLLOVER_SHOW_DETAILS: BotCopy = BotCopy {
    ko: "요약 보기",
    en: "Show summary",
    zh: "显示摘要",
};

pub const DIVIDER_ROLLOVER_HIDE_DETAILS: BotCopy = BotCopy {
    ko: "요약 접기",
    en: "Hide summary",
    zh: "收起摘要",
};

pub const BOT_HEADER_AT_REST: BotCopy = BotCopy {
    ko: "대기 중",
    en: "Ready",
    zh: "就绪",
};

pub const BOT_HEADER_WORKING: BotCopy = BotCopy {
    ko: "응답 중",
    en: "Replying",
    zh: "正在回复",
};

pub const BOT_HEADER_WAITING: BotCopy = BotCopy {
    ko: "확인 필요",
    en: "Needs you",
    zh: "需要你处理",
};

pub const BOT_HEADER_PAUSED: BotCopy = BotCopy {
    ko: "일시정지",
    en: "Paused",
    zh: "已暂停",
};

pub const BOT_HEADER_TASKS: BotCopy = BotCopy {
    ko: "작업",
    en: "Tasks",
    zh: "任务",
};

pub const BOT_HEADER_TASKS_NEEDS_YOU: BotCopy = BotCopy {
    ko: "확인",
    en: "Needs you",
    zh: "需处理",
};

pub const BOT_ITEM_BACK_TO_LIST: BotCopy = BotCopy {
    ko: "목록",
    en: "List",
    zh: "列表",
};

pub const BOT_ITEM_CLOSE_DRAWER: BotCopy = BotCopy {
    ko: "작업실 닫기",
    en: "Close workroom",
    zh: "关闭工作区",
};

pub const CHAT_REPLY_ACTION: BotCopy = BotCopy {
    ko: "답글",
    en: "Reply",
    zh: "回复",
};

pub const CHAT_REPLY_TO_TASK: BotCopy = BotCopy {
    ko: "이 작업에 답글",
    en: "Reply to this task",
    zh: "回复此任务",
};

pub const CHAT_REPLY_BANNER_DISMISS: BotCopy = BotCopy {
    ko: "답글 취소",
    en: "Cancel reply",
    zh: "取消回复",
};

pub const CHAT_REPLY_PREFIX_TAG: BotCopy = BotCopy {
    ko: "답글",
    en: "Reply",
    zh: "回复",
};

pub const CHAT_REPLY_PLACEHOLDER: BotCopy = BotCopy {
    ko: "선택한 내용에 이어서 지시…",
    en: "Follow up on the quoted message…",
    zh: "继续回复引用的消息…",
};

pub(super) const IDENTITY_WATCHES_LABEL: BotCopy = BotCopy {
    ko: "살피는 대상",
    en: "Watches",
    zh: "关注对象",
};

pub(super) const IDENTITY_REPORTS_LABEL: BotCopy = BotCopy {
    ko: "보고 방식",
    en: "Reports",
    zh: "报告方式",
};

pub(super) const BOT_ITEM_CHANGED_FIELD: BotCopy = BotCopy {
    ko: "{field} 바꿈",
    en: "changed {field}",
    zh: "{field}已更改",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_copy_selects_simplified_chinese_and_exposes_all_variants() {
        assert_eq!(
            ARCHIVE_CHATS_HEADING.in_language(Language::Zh),
            "历史对话归档"
        );
        assert_eq!(
            WORKROOM_MORE_FILES.in_language(Language::Zh),
            "还有 {n} 个文件"
        );
        assert_eq!(
            CHAT_REPLY_PLACEHOLDER.in_language(Language::Zh),
            "继续回复引用的消息…"
        );
        assert_eq!(
            ARCHIVE_CHATS_HEADING.variants(),
            ["지난 채팅 아카이브", "Past chat archive", "历史对话归档"]
        );
    }
}
