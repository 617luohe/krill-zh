//! Simplified Chinese (`zh-CN`) copy for [`super::BotCopy`] constants.
//!
//! Kept separate from the upstream `ko`/`en` constants so upstream syncs merge cleanly.
//! Lookup keys on the English copy; unknown entries fall back to English.

static ZH_COPY: &[(&str, &str, &str)] = &[
    (
        "Agent updated in place. Existing chat history is preserved.",
        "에이전트 변경을 반영했습니다. 기존 대화 기록은 그대로 유지됩니다.",
        "已直接更新智能体，现有对话记录保持不变。",
    ),
    ("Back", "목록으로", "返回"),
    ("Cancel reply", "답글 취소", "取消回复"),
    ("Close workroom", "작업실 닫기", "关闭工作区"),
    (
        "Context rolled over to continue",
        "대화를 이어가기 위해 컨텍스트를 정리했습니다",
        "已整理上下文以继续对话",
    ),
    (
        "Could not load transcript",
        "대화 기록을 불러오지 못했습니다",
        "无法加载对话记录",
    ),
    ("Edit schedule", "스케줄 편집", "编辑计划"),
    (
        "Follow up on the quoted message…",
        "선택한 내용에 이어서 지시…",
        "继续回复引用的消息…",
    ),
    ("Hide summary", "요약 접기", "收起摘要"),
    (
        "Linked project changed; the active bot session was reset and will start with the new settings on the next message.",
        "연결된 프로젝트가 변경되어 활성 봇 세션이 초기화되었습니다. 다음 메시지부터 새 설정으로 시작합니다.",
        "关联项目已更改，当前智能体会话已重置；发送下一条消息时将使用新设置。",
    ),
    ("List", "목록", "列表"),
    (
        "Loading transcript…",
        "대화 기록을 불러오는 중…",
        "正在加载对话记录…",
    ),
    ("Local", "로컬 시간대", "本地"),
    ("Needs you", "확인", "需处理"),
    ("Needs you", "확인 필요", "需要你处理"),
    (
        "No archived past chats",
        "아카이브된 지난 채팅이 없습니다",
        "没有已归档的历史对话",
    ),
    ("No files changed", "변경된 파일 없음", "没有文件变更"),
    (
        "No messages to display",
        "표시할 대화 내용이 없습니다",
        "没有可显示的消息",
    ),
    (
        "Open read-only archive",
        "읽기 전용 아카이브 열기",
        "打开只读归档",
    ),
    ("Past chat archive", "지난 채팅 아카이브", "历史对话归档"),
    ("Paused", "일시정지", "已暂停"),
    ("Read-only", "읽기 전용", "只读"),
    ("Ready", "대기 중", "就绪"),
    ("Reply", "답글", "回复"),
    ("Reply to this task", "이 작업에 답글", "回复此任务"),
    ("Replying", "응답 중", "正在回复"),
    ("Reports", "보고 방식", "报告方式"),
    ("Restart session", "세션 재시작", "重启会话"),
    (
        "Session restarted with updated model and effort (chat history preserved).",
        "변경한 모델과 추론 설정으로 세션을 재시작했습니다(대화 유지).",
        "已使用更新后的模型和推理强度重启会话（对话记录已保留）。",
    ),
    ("Show summary", "요약 보기", "显示摘要"),
    ("Tasks", "작업", "任务"),
    (
        "Timezone (optional, e.g. Asia/Seoul)",
        "시간대 (선택, 예: Asia/Seoul)",
        "时区（可选，例如 Asia/Shanghai）",
    ),
    (
        "Updated model and effort applied directly to the chat.",
        "변경한 모델과 추론 설정을 대화에 바로 반영했습니다.",
        "已将更新后的模型和推理强度直接应用到当前对话。",
    ),
    (
        "Updated settings will apply automatically after the current turn finishes.",
        "현재 턴이 끝나면 변경한 설정이 자동으로 반영됩니다.",
        "当前轮次结束后将自动应用更新的设置。",
    ),
    ("Watches", "살피는 대상", "关注对象"),
    ("You", "나", "我"),
    ("changed {field}", "{field} 바꿈", "{field}已更改"),
    ("{n} more files", "파일 {n}개 더", "还有 {n} 个文件"),
];

/// Chinese copy for the English/Korean pair of a `BotCopy`, if translated.
pub(super) fn zh(en: &str, ko: &str) -> Option<&'static str> {
    ZH_COPY
        .binary_search_by(|(key_en, key_ko, _)| (*key_en).cmp(en).then_with(|| (*key_ko).cmp(ko)))
        .ok()
        .map(|index| ZH_COPY[index].2)
}

#[cfg(test)]
mod tests {
    #[test]
    fn bot_copy_selects_simplified_chinese_and_exposes_all_variants() {
        use super::super::{ARCHIVE_CHATS_HEADING, CHAT_REPLY_PLACEHOLDER, WORKROOM_MORE_FILES};
        use crate::i18n::Language;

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
