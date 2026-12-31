//! Lightweight ko/en/zh-CN catalog (MK-094). Every key requires both existing translations; Chinese
//! text is explicit where available and otherwise falls back to English during catalog migration.
//! Only settings owns the active language; views resolve keys when rendering.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{
    OnceLock, RwLock,
    atomic::{AtomicBool, AtomicU8, Ordering},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Ko,
    En,
    #[serde(rename = "zh-CN")]
    Zh,
}

#[derive(Debug)]
pub struct Locale(Language);
impl gpui::Global for Locale {}

static ACTIVE: AtomicU8 = AtomicU8::new(0);
static HAS_LANGUAGE_PACK: AtomicBool = AtomicBool::new(false);

const MAX_INTERNED_TRANSLATION_BYTES: usize = 512 * 1024;

#[derive(Debug, Default)]
struct LanguagePackState {
    active_meta: Option<(String, String, String)>,
    active_overrides: HashMap<String, &'static str>,
    interned_pool: HashMap<String, &'static str>,
    interned_bytes: usize,
}

static LANGUAGE_PACK: OnceLock<RwLock<LanguagePackState>> = OnceLock::new();

fn language_pack_state() -> &'static RwLock<LanguagePackState> {
    LANGUAGE_PACK.get_or_init(|| RwLock::new(LanguagePackState::default()))
}

/// Applies or clears a community plugin language pack overlay (`Message.id -> text`).
/// Uses a bounded, content-deduplicated intern pool so repeated reloads allocate zero extra memory.
pub fn set_plugin_language_pack(
    pack: Option<&krill_proto::plugins::rpc::ResolvedPluginLanguagePack>,
) {
    let Ok(mut state) = language_pack_state().write() else {
        return;
    };
    state.active_overrides.clear();
    let Some(pack) = pack else {
        state.active_meta = None;
        HAS_LANGUAGE_PACK.store(false, Ordering::Release);
        return;
    };
    state.active_meta = Some((
        pack.plugin_key.clone(),
        pack.locale.clone(),
        pack.display_name.clone(),
    ));
    for (id, text) in &pack.strings {
        if id.is_empty() || text.is_empty() {
            continue;
        }
        let static_str: &'static str = if let Some(&existing) = state.interned_pool.get(text) {
            existing
        } else {
            let next = state.interned_bytes.saturating_add(text.len());
            if next > MAX_INTERNED_TRANSLATION_BYTES {
                continue;
            }
            let leaked: &'static str = Box::leak(text.clone().into_boxed_str());
            state.interned_bytes = next;
            state.interned_pool.insert(text.clone(), leaked);
            leaked
        };
        state.active_overrides.insert(id.clone(), static_str);
    }
    HAS_LANGUAGE_PACK.store(!state.active_overrides.is_empty(), Ordering::Release);
}

/// Returns `(plugin_key, locale, display_name)` for the currently active plugin language pack.
#[must_use]
pub fn active_plugin_language_pack() -> Option<(String, String, String)> {
    language_pack_state()
        .read()
        .ok()
        .and_then(|s| s.active_meta.clone())
}

fn lookup_plugin_translation(id: &str) -> Option<&'static str> {
    if !HAS_LANGUAGE_PACK.load(Ordering::Acquire) {
        return None;
    }
    language_pack_state()
        .read()
        .ok()
        .and_then(|s| s.active_overrides.get(id).copied())
}

pub fn language() -> Language {
    match ACTIVE.load(Ordering::Relaxed) {
        1 => Language::En,
        2 => Language::Zh,
        _ => Language::Ko,
    }
}

/// Called on the UI thread before refreshing windows and native menus.
pub fn set_language(language: Language, cx: &mut gpui::App) {
    ACTIVE.store(
        match language {
            Language::Ko => 0,
            Language::En => 1,
            Language::Zh => 2,
        },
        Ordering::Relaxed,
    );
    if cx
        .try_global::<Locale>()
        .is_none_or(|old| old.0 != language)
    {
        cx.set_global(Locale(language));
    }
    gpui_component::set_locale(match language {
        Language::Ko => "ko",
        Language::En => "en",
        Language::Zh => "zh-CN",
    });
}

/// Refresh an `InputState` placeholder only when it differs from `expected` (such as after a
/// runtime `ko <-> en` switch), avoiding unnecessary notifications on normal renders.
pub fn sync_input_placeholder(
    input: &gpui::Entity<gpui_component::input::InputState>,
    expected: impl Into<gpui::SharedString>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    let expected: gpui::SharedString = expected.into();
    if input.read(cx).presentation().placeholder() != &expected {
        input.update(cx, |state, cx| state.set_placeholder(expected, window, cx));
    }
}

/// Refresh a `TextareaState` placeholder only when it differs from `expected`.
pub fn sync_textarea_placeholder(
    input: &gpui::Entity<gpui_component::input::TextareaState>,
    expected: impl Into<gpui::SharedString>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    let expected: gpui::SharedString = expected.into();
    if input.read(cx).presentation().placeholder() != &expected {
        input.update(cx, |state, cx| state.set_placeholder(expected, window, cx));
    }
}

/// Nonlocalized Windows system title prefix, used for parsing rather than UI copy.
pub const WINDOWS_ADMIN_TITLE_KO: &str = "관리자";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Message {
    pub id: &'static str,
    ko: &'static str,
    en: &'static str,
    zh: Option<&'static str>,
}

impl Message {
    /// Whether this message has a native built-in translation for a language rather than
    /// relying on the English fallback (used by catalog coverage tests and audits).
    #[must_use]
    pub const fn has_translation(self, language: Language) -> bool {
        match language {
            Language::Ko | Language::En => true,
            Language::Zh => self.zh.is_some(),
        }
    }

    pub fn in_language(self, language: Language) -> &'static str {
        match language {
            Language::Ko => self.ko,
            Language::En => self.en,
            Language::Zh => self.zh.unwrap_or(self.en),
        }
    }

    pub fn get(self) -> &'static str {
        if let Some(translated) = lookup_plugin_translation(self.id) {
            return translated;
        }
        self.in_language(language())
    }

    /// "Mac"·"Finder"·"Dock"처럼 macOS 이름이 박힌 문구. macOS 밖에서는 `other`(카탈로그 `other_os`)를 쓴다(OWE-834).
    #[must_use]
    pub const fn mac_or(self, other: Self) -> Self {
        if cfg!(target_os = "macos") {
            self
        } else {
            other
        }
    }

    /// Named substitutions permit translators to reorder fields. Replacement values are
    /// inserted once, so braces in paths, errors, or terminal text stay literal.
    pub fn format(self, args: &[(&str, &str)]) -> String {
        self.format_in(language(), args)
    }

    /// Same as [`Self::format`], in an explicit `language`.
    pub fn format_in(self, language: Language, args: &[(&str, &str)]) -> String {
        let template = self.in_language(language);
        let mut result = String::new();
        let mut rest = template;
        while let Some((prefix, field)) = rest.split_once('{') {
            result.push_str(prefix);
            let Some((name, tail)) = field.split_once('}') else {
                result.push('{');
                result.push_str(field);
                return result;
            };
            if let Some((_, value)) = args.iter().find(|(key, _)| *key == name) {
                result.push_str(value);
            } else {
                result.push('{');
                result.push_str(name);
                result.push('}');
            }
            rest = tail;
        }
        result.push_str(rest);
        result
    }
}

// Keep catalog results static and allocation-free on every platform. Windows/Linux hints
// follow keys::windows_keys, including Shift/Alt needed to preserve terminal controls.
macro_rules! platform_text {
    ($mac:literal, $other:literal) => {
        if cfg!(target_os = "macos") {
            $mac
        } else {
            $other
        }
    };
}

macro_rules! catalog {
    ($($group:ident { $($key:ident $( [$id:literal] )? => $values:tt),* $(,)? })*) => {
        pub mod catalog {
            $(pub mod $group {
                $(pub const $key: super::super::Message = super::super::Message {
                    id: catalog!(@id $group, $key $(, $id)?),
                    ko: catalog!(@ko $values),
                    en: catalog!(@en $values),
                    zh: catalog!(@zh $values),
                };)*
            })*
        }
        pub const ALL: &[Message] = &[$($(catalog::$group::$key),*),*];
    };
    (@id $group:ident, $key:ident, $id:literal) => { $id };
    (@id $group:ident, $key:ident) => { concat!(stringify!($group), ".", stringify!($key)) };
    (@ko ($ko:expr, $en:expr)) => { $ko };
    (@ko ($ko:expr, $en:expr,)) => { $ko };
    (@ko ($ko:expr, $en:expr, $zh:expr)) => { $ko };
    (@ko ($ko:expr, $en:expr, $zh:expr,)) => { $ko };
    (@en ($ko:expr, $en:expr)) => { $en };
    (@en ($ko:expr, $en:expr,)) => { $en };
    (@en ($ko:expr, $en:expr, $zh:expr)) => { $en };
    (@en ($ko:expr, $en:expr, $zh:expr,)) => { $en };
    (@zh ($ko:expr, $en:expr)) => { None };
    (@zh ($ko:expr, $en:expr,)) => { None };
    (@zh ($ko:expr, $en:expr, $zh:expr)) => { Some($zh) };
    (@zh ($ko:expr, $en:expr, $zh:expr,)) => { Some($zh) };
}

catalog! {
    chat_preview {
        USER => ("채팅 화면을 더 읽기 쉽게 정리해 주세요.\nKeep my terminal session running while we review the conversation.", "Make the chat easier to read.\nKeep my terminal session running while we review the conversation.", "请让聊天内容更易阅读。\n查看对话时，请保持我的终端会话运行。"),
        REASONING => ("먼저 메시지의 위계를 살펴보고, 대화와 도구 실행 내역을 구분하겠습니다.\nLong diagnostic details remain available when expanded.", "I will review the message hierarchy and separate conversation from tool activity.\nLong diagnostic details remain available when expanded.", "我会检查消息层级，并将对话与工具活动区分开。\n展开后仍可查看较长的诊断详情。"),
        TOOL_RESULT => ("Read complete. Message history and terminal remain attached.\n한글과 English가 섞인 긴 도구 출력도 펼쳐서 확인할 수 있습니다.", "Read complete. Message history and terminal remain attached.\nLong tool output can be expanded for review.", "读取完成。消息历史和终端仍保持关联。\n较长的工具输出可以展开查看。"),
        ASSISTANT => ("대화 내용은 넓게 읽고, 도구 실행 과정은 필요한 때 펼칠 수 있도록 정리했습니다.\n\n```rust\nfn main() {\n    println!(\"Hello, Krill!\");\n}\n```\n\nYou can copy this message or the code separately.", "Conversation stays readable while tool activity expands on demand.\n\n```rust\nfn main() {\n    println!(\"Hello, Krill!\");\n}\n```\n\nYou can copy this message or the code separately.", "对话内容保持易读，工具活动可按需展开。\n\n```rust\nfn main() {\n    println!(\"Hello, Krill!\");\n}\n```\n\n你可以分别复制此消息或代码。"),
        REVIEW => ("화면 검토", "Review layout", "查看布局"),
        QUESTION => ("어떤 동작을 먼저 확인할까요?", "Which behavior should we review first?", "我们应该先检查哪项行为？"),
    }
    artifacts {
        TITLE => ("아티팩트", "Artifacts", "产物"),
        DESCRIPTION => ("문서와 시각 자료는 기본으로 Krill 아티팩트로 만들어집니다. 발행한 링크를 여기서 확인하세요.", "Documents and visual deliverables use Krill artifacts by default. Find published links here.", "文档和视觉交付物默认采用 Krill 产物，在此查看已发布的链接。"),
        CLOSE => ("닫기", "Close", "关闭"),
        SEARCH => ("아티팩트 검색…", "Search artifacts…", "搜索产物…"),
        REFRESH => ("새로고침", "Refresh", "刷新"),
        LOADING => ("아티팩트를 불러오는 중…", "Loading artifacts…", "正在加载产物…"),
        EMPTY => ("아직 발행한 아티팩트가 없습니다. 에이전트에게 문서나 시각 자료를 만들어 달라고 요청하세요.", "No published artifacts yet. Ask an agent to create a document or visual deliverable.", "尚未发布产物。请让智能体创建文档或视觉交付物。"),
        NO_MATCHES => ("검색 결과가 없습니다.", "No matching artifacts.", "没有匹配的产物。"),
        MORE => ("더 불러오기", "Load more", "加载更多"),
        COPY => ("링크 복사", "Copy link", "复制链接"),
        OPEN => ("열기", "Open", "打开"),
        TAB => ("아티팩트", "Artifacts", "产物"),
        COPY_LINK => ("링크 복사", "Copy link", "复制链接"),
        DELETE => ("삭제", "Delete", "删除"),
        EXPIRES => ("만료 {date}", "Expires {date}", "{date} 到期"),
        COPIED => ("링크를 복사했습니다: {url}", "Copied link: {url}", "已复制链接：{url}"),
        DELETED => ("{name} 링크를 지웠습니다. 더 이상 공개 링크로 열 수 없습니다.", "Deleted {name}. It can no longer be opened from its public link.", "已删除 {name}。其公开链接已无法打开。"),
        ERROR => ("아티팩트 작업 실패: {error}", "Artifact action failed: {error}", "产物操作失败：{error}"),
        DISABLED => ("이 기기에서 공개 공유가 꺼져 있습니다. 설정 > 아티팩트에서 켜세요.", "Public sharing is off on this device. Turn it on in Settings > Artifacts.", "此设备的公开分享已关闭。请在“设置 > 产物”中开启。"),
        SHARE_BUTTON => ("공유", "Share", "分享"),
        SHARE_TOOLTIP => ("아티팩트로 공유: 공개 링크를 만들거나 기존 링크의 내용을 갱신합니다", "Share as artifact: create a public link or update the existing one", "作为产物分享：创建公开链接或更新现有链接"),
        SHARING => ("공유 중…", "Sharing…", "正在分享…"),
        SHARED => ("공개 링크를 만들고 복사했습니다: {url}", "Created and copied the public link: {url}", "已创建并复制公开链接：{url}"),
        UPDATED => ("공개 링크 내용을 갱신하고 복사했습니다: {url}", "Updated and copied the public link: {url}", "已更新并复制公开链接：{url}"),
        SHARE_REMOTE_UNSUPPORTED => ("원격 호스트의 파일은 아직 공유할 수 없습니다. 이 기기의 파일만 공유합니다.", "Files on a remote host can't be shared yet. Only files on this device can be shared.", "尚无法分享远程主机上的文件。只能分享此设备上的文件。"),
        COL_NAME => ("이름", "Name", "名称"),
        COL_TYPE => ("유형", "Type", "类型"),
        COL_SIZE => ("크기", "Size", "大小"),
        COL_UPDATED => ("업데이트", "Updated", "已更新"),
        COL_EXPIRES => ("만료", "Expires", "过期时间"),
        COL_ACTIONS => ("작업", "Actions", "操作"),
        RETRY => ("다시 시도", "Retry", "重试"),
        EMPTY_HEADING => ("공유한 아티팩트가 없습니다", "No shared artifacts", "没有已分享的产物"),
        EMPTY_DESC => ("HTML 또는 Markdown 파일을 열고 아티팩트로 공유를 선택하거나 에이전트에게 공유를 요청하세요.", "Open an HTML or Markdown file and select Share as artifact, or ask your agent to share it.", "打开 HTML 或 Markdown 文件并选择分享为产物，或让智能体分享"),
        MORE_HEADING => ("더 많은 아티팩트가 있습니다", "More artifacts are available", "还有更多产物"),
        MORE_DESC => ("표시할 아티팩트가 아직 없습니다. 다음 페이지를 불러오세요.", "No artifacts are loaded yet. Load the next page to continue browsing.", "尚未加载任何产物。请加载下一页以继续浏览。"),
        PUBLISHING_OFF_HEADING => ("공개 공유가 꺼져 있습니다", "Publishing is turned off", "发布已关闭"),
        PUBLISHING_OFF_DESC => ("공개 아티팩트 링크를 새로 만들거나 갱신하려면 공개 공유를 켜세요.", "Enable public sharing to create or update public artifact links.", "开启公开分享，以创建或更新产物的公开链接。"),
        ENABLE_SHARING => ("공개 공유 켜기", "Enable public sharing", "开启公开分享"),
        SHARING_ON => ("공개 공유 켜짐", "Public sharing on", "公开分享已开启"),
        SHARING_OFF => ("공개 공유 꺼짐", "Public sharing off", "公开分享已关闭"),
        OPEN_IN_BROWSER => ("브라우저에서 열기", "Open in browser", "在浏览器中打开"),
        PREVIEW_TITLE => ("아티팩트 미리보기", "Artifact preview", "产物预览"),
        PREVIEW_SUBTITLE => ("호스팅된 공개 링크 및 로컬 원본 파일 요약입니다.", "Hosted public link and local source summary.", "托管公开链接及本地源文件摘要。"),
        LOCAL_SOURCE => ("로컬 원본", "Local source", "本地源文件"),
        SLUG_LABEL => ("슬러그", "Slug", "短链标识"),
        RETENTION_TITLE => ("공유 기한", "Sharing period", "分享期限"),
        RETENTION_DEFAULT => ("새 링크 기본 기한", "Default period for new links", "新链接的默认期限"),
        RETENTION_HINT => ("선택한 날부터 기한을 다시 계산합니다. 내용 수정 시에도 이 기간을 유지합니다.", "The period starts when selected and renews on content updates.", "期限从选择时开始计算，并在内容更新时重新计时。"),
        RETENTION_DEFAULT_HINT => ("기존 링크의 기한은 바뀌지 않습니다. 파일당 최대 10 MiB.", "Existing links keep their period. Up to 10 MiB per file.", "现有链接会保留其期限。每个文件最大 10 MiB。"),
        RETENTION_7 => ("7일", "7d", "7 天"),
        RETENTION_30 => ("30일", "30d", "30 天"),
        RETENTION_90 => ("90일", "90d", "90 天"),
        RETENTION_365 => ("1년", "1yr", "1 年"),
        RETENTION_DAYS => ("{days}일", "{days} days", "{days} 天"),
        RETENTION_NEVER => ("무기한", "Never", "从不"),
        PUBLIC_SHARING => ("공개 공유", "Public sharing", "公开分享"),
        BACK_TO_LIST => ("목록으로", "Back to list", "返回列表"),
        OPEN_LOCAL => ("로컬 파일 열기", "Open local file", "打开本地文件"),
        PREVIEW_RENDERED => ("미리보기", "Preview", "预览"),
        PREVIEW_SOURCE => ("원본", "Source", "来源"),
        PREVIEW_LOADING => ("내용을 불러오는 중…", "Loading content…", "正在加载内容…"),
    }
    automations {
        TITLE => ("자동화", "Automations", "自动化"),
        CLOSE => ("닫기", "Close", "关闭"),
        SEARCH => ("자동화 검색…", "Search automations…", "搜索自动化…"),
        SEARCH_RUNS => ("실행 기록 검색…", "Search runs…", "搜索运行…"),
        FILTERS => ("필터", "Filters", "筛选条件"),
        CLEAR_FILTERS => ("필터 초기화", "Clear filters", "清除筛选"),
        FILTER_STATUS => ("상태", "Status", "状态"),
        FILTER_LAST_RUN => ("마지막 실행", "Last run", "最后一次运行"),
        FILTER_AGENT => ("에이전트", "Agent", "智能体"),
        FILTER_ALL => ("전체", "All", "全部"),
        STATUS_ENABLED => ("활성", "Enabled", "启用"),
        STATUS_PAUSED => ("일시정지", "Paused", "已暂停"),
        LAST_RUN_FAILED => ("실패", "Failed", "失败"),
        LAST_RUN_SUCCEEDED => ("성공", "Succeeded", "成功"),
        LAST_RUN_NEVER => ("실행 기록 없음", "Never ran", "从未运行"),
        RUNS_BTN => ("실행 기록", "Runs", "运行"),
        NEW_AUTOMATION => ("+ 새 자동화", "+ New Automation", "+ 新建自动化"),
        REFRESH => ("새로고침", "Refresh", "刷新"),
        COL_NAME => ("이름", "Name", "名称"),
        COL_SCHEDULE => ("스케줄", "Schedule", "日程"),
        COL_PROJECT => ("프로젝트", "Project", "项目"),
        COL_NEXT_RUN => ("다음 실행", "Next run", "下次运行"),
        COL_LAST_RUN => ("마지막 실행", "Last run", "最后一次运行"),
        COL_STATUS => ("상태", "Status", "状态"),
        COL_AGENT => ("에이전트", "Agent", "智能体"),
        COL_ACTIONS => ("작업", "Actions", "操作"),
        NEXT_RUN_PAUSED => ("일시정지됨", "Paused", "已暂停"),
        LAST_RUN_NONE => ("없음", "Never", "从不"),
        ACT_RUN_NOW => ("즉시 실행", "Run Now", "立即运行"),
        ACT_EDIT => ("편집", "Edit", "编辑"),
        ACT_PAUSE => ("일시정지", "Pause", "暂停"),
        ACT_RESUME => ("재개", "Resume", "恢复"),
        ACT_DELETE => ("삭제", "Delete", "删除"),
        EMPTY_TITLE => ("아직 등록된 자동화가 없습니다", "No automations yet", "暂无自动化"),
        EMPTY_DESC => ("정해진 스케줄에 따라 에이전트 프롬프트를 자동 실행합니다. 새 자동화를 만들거나 아래 템플릿으로 시작하세요.", "Run agent prompts automatically on a schedule. Create a new automation or start from a template below.", "按计划自动运行智能体提示词。创建新自动化，或从下方模板开始。"),
        NO_MATCHES => ("조건과 일치하는 자동화가 없습니다.", "No automations match your filters.", "没有符合筛选条件的自动化。"),
        TEMPLATES_HEADING => ("템플릿으로 시작", "Start from a template", "从模板开始"),
        TPL_AUDIT_CATEGORY => ("저장소 상태", "Repo health", "仓库健康"),
        TPL_AUDIT_NAME => ("평일 저장소 점검", "Weekday repo audit", "工作日仓库审计"),
        TPL_AUDIT_SUMMARY => ("평일 아침마다 브랜치 위생 상태, 실패 위험, 유지보수 항목을 점검합니다.", "Check branch hygiene, failing patterns, and maintenance drift every weekday morning.", "每个工作日早晨检查分支整洁情况、失败模式和需要维护的偏差。"),
        TPL_RELEASE_CATEGORY => ("릴리스 준비", "Release prep", "发布准备"),
        TPL_RELEASE_NAME => ("릴리스 준비 점검", "Release readiness", "发布准备情况"),
        TPL_RELEASE_SUMMARY => ("최근 머지된 변경 사항, 릴리스 차단 요인, 미검증 영역을 요약합니다.", "Summarize merged changes, release blockers, and untested areas before cutting a build.", "在构建版本前，总结已合并的更改、发布阻碍和未测试区域。"),
        TPL_REVIEW_CATEGORY => ("정기 리뷰", "Recurring review", "定期评审"),
        TPL_REVIEW_NAME => ("일일 변경 사항 리뷰", "Daily change review", "每日变更回顾"),
        TPL_REVIEW_SUMMARY => ("최근 커밋과 열린 작업을 스캔해 회귀 위험이나 누락된 후속 조치를 찾습니다.", "Scan recent commits and active work for regressions, risky diffs, or missing follow-ups.", "扫描近期提交和正在进行的改动，查找回归、高风险差异或遗漏的后续事项。"),
        TPL_QUEUE_CATEGORY => ("유지보수", "Maintenance", "维护"),
        TPL_QUEUE_NAME => ("매시간 큐 점검", "Hourly queue check", "每小时排队检查"),
        TPL_QUEUE_SUMMARY => ("중요한 워크플로 큐를 주기적으로 확인하고 조치가 필요할 때만 보고합니다.", "Keep an eye on an important workflow queue and report only when action is needed.", "关注重要的工作流队列，仅在需要处理时报告。"),
        TAB_OVERVIEW => ("개요", "Overview", "概览"),
        TAB_RUNS => ("실행 기록", "Runs", "运行"),
        META_SCHEDULE => ("스케줄", "Schedule", "日程"),
        META_NEXT_RUN => ("다음 실행", "Next run", "下次运行"),
        META_RUN_LOCATION => ("실행 위치", "Run location", "运行位置"),
        META_PRECHECK => ("사전 조건 (Precheck)", "Precheck", "预检查"),
        META_AGENT => ("에이전트", "Agent", "智能体"),
        META_COMMAND => ("명령어", "Command", "命令"),
        META_LAST_RUN => ("마지막 실행", "Last run", "最后一次运行"),
        LOCATION_ISOLATE => ("실행마다 새 격리 워크트리", "New workspace each run", "每次运行新工作区"),
        LOCATION_REUSE => ("기존 폴더 재사용", "Reuse existing folder", "复用现有文件夹"),
        PRECHECK_NONE => ("없음", "None", "无"),
        PROMPT_HEADING => ("프롬프트", "Prompt", "提示"),
        SHOW_MORE => ("더 보기", "Show more", "展开"),
        SHOW_LESS => ("접기", "Show less", "收起"),
        RUN_HISTORY_HEADING => ("실행 기록", "Run history", "运行记录"),
        RUN_HISTORY_SUMMARY => ("총 {total}회 · 완료 {completed}회", "{total} runs · {completed} completed", "共 {total} 次运行 · 已完成 {completed} 次"),
        COL_WORKSPACE => ("작업 폴더", "Workspace", "工作区"),
        COL_TRIGGERED => ("실행 시각", "Triggered", "已触发"),
        COL_AUTOMATION => ("자동화", "Automation", "自动化"),
        SUMMARY_SUCCESS_24H => ("성공 · 24시간", "Successful · 24h", "成功 · 24 小时"),
        SUMMARY_FAILED_24H => ("실패 · 24시간", "Failed · 24h", "失败 · 24 小时"),
        SUMMARY_SUCCESS_7D => ("성공 · 7일", "Successful · 7d", "成功 · 7 天"),
        SUMMARY_FAILED_7D => ("실패 · 7일", "Failed · 7d", "失败 · 7 天"),
        FILTER_ALL_STATUSES => ("모든 상태", "All statuses", "全部状态"),
        FILTER_SUCCESSFUL => ("성공", "Successful", "成功"),
        FILTER_IN_PROGRESS => ("실행 중", "In progress", "进行中"),
        FILTER_SKIPPED => ("건너뜀", "Skipped", "已跳过"),
        RUN_DETAILS_BREADCRUMB => ("실행 상세", "Run details", "运行详情"),
        RERUN_BTN => ("다시 실행", "Rerun", "重新运行"),
        MODAL_CREATE_TITLE => ("자동화 만들기", "Create automation", "创建自动化"),
        MODAL_EDIT_TITLE => ("자동화 편집", "Edit automation", "编辑自动化"),
        USE_TEMPLATE => ("템플릿 사용", "Use template", "使用模板"),
        NAME_PLACEHOLDER => ("예: weekday-repo-audit", "e.g. weekday-repo-audit", "例如 weekday-repo-audit"),
        PROMPT_HINT => ("스킬, 파일 경로 및 /goal 같은 내장 명령을 지원합니다.", "Supports skills, file paths, and built-in commands like /goal.", "支持技能、文件路径和 /goal 等内置命令。"),
        CADENCE_HOURLY => ("매시간", "Hourly", "每小时"),
        CADENCE_DAILY => ("매일", "Daily", "每天"),
        CADENCE_WEEKDAYS => ("평일", "Weekdays", "工作日"),
        CADENCE_WEEKLY => ("매주", "Weekly", "每周"),
        CADENCE_CUSTOM => ("사용자 지정 Cron", "Custom cron", "自定义 cron"),
        FOOTER_AUTO_NOTE => ("저장하면 일시정지할 때까지 스케줄에 따라 자동 실행됩니다.", "Once saved, runs automatically on schedule until paused.", "保存后，将按计划自动运行，直到暂停。"),
        CREATE_BTN => ("만들기", "Create", "创建"),
        SAVE_CHANGES_BTN => ("변경사항 저장", "Save Changes", "保存更改"),
        BADGE_ONCE => ("1회", "Once", "一次"),
        BADGE_EVENT_ONLY => ("이벤트", "Event", "事件"),
        META_TRIGGERS => ("이벤트 트리거", "Event triggers", "事件触发器"),
        NEXT_RUN_ON_EVENT => ("이벤트 대기", "On event", "等待事件"),
        NEXT_RUN_ONCE_DEADLINE => ("마감 · {time}", "By {time}", "{time} 前"),
        TRIGGERS_NONE => ("없음", "None", "无"),
        ERR_SCHEDULE_ID_EXISTS => ("이미 존재하는 자동화 ID입니다", "schedule ID already exists", "计划 ID 已存在"),
        ERR_SCHEDULE_NOT_FOUND => ("자동화가 더 이상 존재하지 않습니다", "schedule no longer exists", "计划已不存在"),
    }
    bots {
        TITLE => ("봇", "Bots", "机器人"),
        NB_TITLE => ("새 봇", "New bot", "新机器人"),
        NB_SUBTITLE => ("이름과 메모리, 자동화를 갖춘 AI 팀원입니다. 한 컴퓨터의 폴더 하나에서 지냅니다.", "Your AI teammate, with a name, memory and automations. It lives in a folder on one computer.", "你的 AI 队友，拥有名称、记忆和自动化。它生活在一台电脑的某个文件夹中。"),
        NB_FROM_TEMPLATE => ("{template} 템플릿에서 시작", "From the {template} template", "使用“{template}”模板"),
        NB_PICTURE => ("사진", "Picture", "头像"),
        NB_PREV_PICTURE => ("이전 사진", "Previous picture", "上一个头像"),
        NB_NEXT_PICTURE => ("다음 사진", "Next picture", "下一个头像"),
        NB_MASCOT_N => ("마스코트 {n}/{total}", "Mascot {n} of {total}", "第 {n} 个吉祥物，共 {total} 个"),
        NB_YOUR_IMAGE => ("내 이미지", "Your image", "你的图片"),
        NB_BACKGROUND => ("배경색", "Background color", "背景色"),
        NB_UPLOAD => ("업로드", "Upload", "上传"),
        NB_UPLOAD_REST => (", 끌어 놓기, 붙여넣기로 이미지 넣기", ", drop, or paste an image", "、拖放或粘贴图片"),
        NB_IMG_TOO_BIG => ("이미지가 10MB를 넘습니다.", "That image is over 10 MB.", "该图片超过 10 MB。"),
        NB_IMG_UNREADABLE => ("이 이미지를 읽을 수 없습니다. PNG나 JPEG로 해 보세요.", "Krill can't read that image. Try PNG or JPEG.", "Krill 无法读取该图片。请尝试 PNG 或 JPEG 格式。"),
        NB_IMG_TOO_SMALL => ("너무 작습니다. 128px 이상인 이미지를 쓰세요.", "Too small. Use an image at least 128 px.", "图片太小。请使用至少 128 px 的图片。"),
        NB_NAME_PLACEHOLDER => ("봇 이름", "Name your bot", "为你的机器人命名"),
        NB_PURPOSE_PLACEHOLDER => ("하는 일 (선택)", "Describe its job (optional)", "描述它的职责（可选）"),
        NB_DEFAULT_NAME => ("새 봇", "New bot", "新机器人"),
        NB_RUNS_LINE => ("{host}에서 {agent} 에이전트로 실행", "Runs on {host} with {agent}", "在 {host} 上使用 {agent} 运行"),
        NB_CHANGE => ("변경", "Change", "更改"),
        NB_NO_AGENTS => ("이 컴퓨터에 쓸 수 있는 채팅 에이전트가 없습니다.", "No chat agents available on this computer.", "此电脑上没有可用的聊天智能体。"),
        NB_VAL_ADD_NAME => ("이름을 입력하세요", "Add a name", "添加名称"),
        NB_VAL_TOO_LONG => ("너무 깁니다 · {count}/{max}", "Too long · {count}/{max}", "内容过长 · {count}/{max}"),
        NB_VAL_OFFLINE => ("오프라인", "Offline", "离线"),
        NB_VAL_UPDATE_KRILL => ("Krill 업데이트 필요", "Update Krill", "更新 Krill"),
        NB_VAL_BOTS_UNAVAILABLE => ("봇을 사용할 수 없음", "Bots unavailable", "机器人不可用"),
        NB_VAL_NO_AGENTS_SHORT => ("에이전트 없음", "No agents", "无智能体"),
        NB_VAL_NO_AGENTS_AVAILABLE => ("쓸 수 있는 에이전트가 없습니다", "No agents available", "没有可用的智能体"),
        NB_VAL_AGENT_UNAVAILABLE => ("선택한 에이전트를 이 컴퓨터에서 쓸 수 없습니다", "Selected agent is not available on this computer", "所选智能体在此电脑上不可用"),
        NB_VAL_PICTURE_LOADING => ("이미지를 불러오는 중…", "Picture loading…", "正在加载图片…"),
        NB_COMPUTER => ("컴퓨터", "Computer", "电脑"),
        NB_COMPUTER_HINT => ("봇이 실행되는 곳입니다.", "Where the bot runs.", "机器人运行的位置。"),
        NB_HOST_NO_BOTS => ("{host}의 Krill은 봇을 지원하지 않습니다", "Krill on {host} can’t run bots yet", "{host} 上的 Krill 尚无法运行机器人"),
        NB_HOST_NO_BOTS_VERSION => ("{host}의 Krill {version}은 봇을 지원하지 않습니다", "Krill {version} on {host} can’t run bots yet", "{host} 上的 Krill {version} 尚无法运行机器人"),
        NB_HOST_UNREACHABLE => ("{host}에 연결할 수 없습니다", "Can’t reach {host}", "无法连接到 {host}"),
        NB_HOST_UPDATE_ACTION => ("업데이트", "Update", "更新"),
        NB_AGENT => ("에이전트", "Agent", "智能体"),
        NB_START_FROM_TEMPLATE => ("템플릿에서 시작", "Start from a template", "从模板开始"),
        NB_CREATE => ("봇 만들기", "Create bot", "创建机器人"),
        NB_CREATE_SHORT => ("만들기", "Create", "创建"),
        NB_CREATING_SHORT => ("만드는 중…", "Creating…", "创建中…"),
        NB_NAME_LABEL => ("이름", "Name", "名称"),
        NB_PURPOSE_LABEL => ("정체성", "Identity", "身份"),
        NB_IDENTITY_PLACEHOLDER => ("이 봇이 누구이고 무엇을 하는지", "Who it is and what it does", "它是谁，负责做什么"),
        NB_CHANGE_PICTURE => ("사진 바꾸기", "Change picture", "更换头像"),
        NB_IMG_SAVED => ("사진이 업데이트됨", "Picture updated", "头像已更新"),
        NB_IMG_UNDO => ("되돌리기", "Undo", "撤销"),
        NB_IMG_DROP => ("놓아서 이미지 적용", "Drop to use", "拖放以使用"),
        NB_IMG_DROP_LINE => ("놓으면 이 이미지를 씁니다", "Drop to use this image", "拖放以使用此图片"),
        NB_UPLOAD_PASTE_OR_DROP => ("직접 업로드, 붙여넣기 또는 끌어 놓기", "or upload, paste or drop your own", "或自行上传、粘贴或拖放"),
        NB_PASTE_HINT => (platform_text!("⌘V로 이미지 붙여넣기", "Ctrl+V로 이미지 붙여넣기"), platform_text!("Paste an image with ⌘V", "Paste an image with Ctrl+V"), platform_text!("使用 ⌘V 粘贴图片", "使用 Ctrl+V 粘贴图片")),
        COLOR_CUSTOM => ("사용자 지정 색", "Custom color", "自定义颜色"),
        COLOR_HEX_PLACEHOLDER => ("#rrggbb", "#rrggbb", "#rrggbb"),
        COLOR_APPLY => ("적용", "Apply", "应用"),
        AVATAR_GEN_FACE => ("사진 만들기", "Generate a picture", "生成头像"),
        AVATAR_GEN_PLACEHOLDER => ("봇의 모습을 설명하세요…", "Describe your bot's look…", "描述你机器人的外观…"),
        AVATAR_GEN_DESCRIBE => ("사진 설명", "Picture description", "头像描述"),
        AVATAR_GEN_GENERATE => ("만들기", "Generate", "生成"),
        AVATAR_GEN_GENERATING => ("만드는 중…", "Generating…", "生成…"),
        AVATAR_GEN_CANCEL => ("취소", "Cancel", "取消"),
        AVATAR_GEN_CANCEL_RUNNING => ("만들기 취소", "Cancel generating", "取消生成"),
        AVATAR_GEN_EDIT => ("설명 수정", "Edit description", "编辑描述"),
        AVATAR_GEN_WITH_AGENT => ("{agent}(으)로 만들기", "Generate with {agent}", "使用 {agent} 生成"),
        AVATAR_GEN_ERR_REAL_PERSON => ("아바타에는 실존 인물을 그릴 수 없습니다. 캐릭터를 설명해 주세요.", "Avatars can't show real people. Describe a character instead.", "头像不能使用真人。请改为描述一个角色。"),
        AVATAR_GEN_ERR_SIGNED_OUT => ("{agent}에 로그인되어 있지 않습니다. 로그인한 뒤 다시 시도하세요.", "{agent} isn't signed in. Sign in to it, then try again.", "{agent} 未登录。请先登录，然后重试。"),
        AVATAR_GEN_ERR_USAGE_LIMIT => ("{agent} 사용 한도에 도달했습니다. 나중에 다시 시도하세요.", "{agent} hit its usage limit. Try again later.", "{agent} 已达到使用上限。请稍后重试。"),
        AVATAR_GEN_ERR_NO_IMAGE => ("{agent}에서 이미지를 만들지 못했습니다. 설명을 다르게 적어 보세요.", "{agent} didn't make an image. Try rewording your description.", "{agent} 未生成图片。请尝试换一种描述方式。"),
        AVATAR_GEN_ERR_TIMED_OUT => ("{agent} 응답 시간이 초과됐습니다. 다시 시도하세요.", "{agent} took too long. Try again.", "{agent} 耗时过长。请重试。"),
        AVATAR_GEN_ERR_UNAVAILABLE => ("이미지를 만들 수 있는 설치된 에이전트가 없습니다.", "No installed agent can make images.", "没有已安装的智能体能够生成图片。"),
        AVATAR_GEN_ERR_FAILED => ("{agent}에서 이미지를 만들지 못했습니다. 다시 시도하세요.", "{agent} couldn't make an image. Try again.", "{agent} 无法生成图片。请重试。"),
        NB_WATCHES => ("살피는 대상", "Watches", "关注对象"),
        NB_DOES => ("하는 일", "Does", "负责"),
        NB_REPORTS => ("보고 방식", "Reports", "报告方式"),
        NB_TAKES_OVER => ("이어받는 작업 공간", "Takes over", "接管"),
        NB_AGENTS_KEEP_RUNNING => ("기존 에이전트는 계속 실행됩니다.", "Their agents keep running.", "其中的智能体会继续运行。"),
        NB_TEMPLATE_SHORT => ("템플릿", "Template", "模板"),
        NB_FOLDER_PREVIEW => ("폴더: {path}", "Folder: {path}", "文件夹：{path}"),
        NB_USING_CHAT_DEFAULT => ("채팅 기본값을 사용 중입니다. 백그라운드 실행은 에이전트 설정을 따릅니다.", "Using your chat default. Background runs use your Agents setting.", "正在使用你的聊天默认设置。后台运行使用你的“智能体”设置。"),
        NB_USE_CHAT_DEFAULTS => ("채팅 기본값 사용", "Use chat defaults", "使用聊天默认设置"),
        NB_PERMISSION => ("권한", "Permission", "权限"),
        NB_PERMISSION_ASK => ("실행 전 확인", "Ask", "询问"),
        NB_PERMISSION_FULL => ("전체 접근", "Full access", "完全访问"),
        NB_PERMISSION_SAME_AS_CHATS => ("채팅 설정과 같게", "Same as chats", "与聊天相同"),
        NB_EFFORT => ("추론 강도", "Reasoning effort", "推理强度"),
        NB_PROJECT => ("연결된 프로젝트", "Linked project", "关联项目"),
        NB_PROJECT_NONE => ("없음 (자체 폴더)", "None (own folder)", "无（使用自己的文件夹）"),
        NB_PROJECT_HELP => ("선택 사항입니다. 연결하지 않으면 프로젝트 없이 자체 폴더로 동작합니다.", "Optional. Without one, the bot runs in its own folder.", "可选。未关联时，机器人会在自己的文件夹中运行。"),
        NB_HOST_GROUP_THIS => ("이 컴퓨터", "This computer", "此电脑"),
        NB_HOST_GROUP_SERVERS => ("원격 서버", "Remote servers", "远程服务器"),
        NB_HOST_RECONNECT => ("다시 연결", "Reconnect", "重新连接"),
        NB_HOST_RECONNECTING => ("연결 중…", "Reconnecting…", "正在重新连接…"),
        NB_ADD_REMOTE => ("원격 호스트 연결…", "Connect remote host…", "连接远程主机…"),
        NB_NO_HOSTS_MATCH => ("일치하는 컴퓨터가 없습니다", "No computers match", "没有匹配的电脑"),
        NB_TPL_PART_APPS_ONE => ("앱 1개", "1 app", "1 个应用"),
        NB_TPL_PART_APPS_MANY => ("앱 {n}개", "{n} apps", "{n} 个应用"),
        NB_TPL_PART_SKILLS_ONE => ("스킬 1개", "1 skill", "1 个技能"),
        NB_TPL_PART_SKILLS_MANY => ("스킬 {n}개", "{n} skills", "{n} 个技能"),
        NB_TPL_PART_SKILLS_PARTIAL => ("스킬 {on}/{total}", "{on} of {total} skills", "{on}/{total} 个技能"),
        NB_TPL_PART_ROUTINES_ONE => ("일정 1개", "1 schedule", "1 个计划"),
        NB_TPL_PART_ROUTINES_MANY => ("일정 {n}개", "{n} schedules", "{n} 个计划"),
        NB_TPL_PART_EVENTS_ONE => ("자동화 1개", "1 automation", "1 个自动化"),
        NB_TPL_PART_EVENTS_MANY => ("자동화 {n}개", "{n} automations", "{n} 个自动化"),
        NB_TPL_STARTS_OFF => ("꺼진 상태로 시작", "Starts off", "默认关闭"),
        NB_TPL_MANUAL_SETUP => ("직접 설정 필요", "Needs setup by you", "需由你设置"),
        NB_TPL_PICKS_IN_CHAT => ("첫 대화에서 선택", "Picks in its first chat", "在首次聊天中选择"),
        NB_TPL_NO_PACKAGES_HOST => ("{host}에서는 템플릿 설명(SOUL)만 적용됩니다.", "On {host}, only the template instructions apply.", "在 {host} 上，仅应用模板说明。"),
        NB_COMES_WITH => ("함께 들어 있는 것", "Comes with", "包含内容"),
        NB_COMES_WITH_TIP => ("일정은 꺼진 채로 시작합니다. 자동화와 커넥터는 저장소나 채널을 고른 뒤 첫 대화에서 설정합니다.", "Schedules start turned off. Automations and connectors are set up in its first chat, once you pick the repo or channel.", "计划初始为关闭状态。选定仓库或频道后，会在它的首次聊天中设置自动化和连接器。"),
        NB_ADD_SKILL => ("{skill} 스킬 추가", "Add the {skill} skill", "添加 {skill} 技能"),
        NB_OFF => ("꺼짐", "Off", "关闭"),
        NB_FIRST_CHAT => ("첫 대화", "First chat", "首次聊天"),
        NB_NOT_CONNECTED => ("연결 안 됨", "Not connected", "未连接"),
        NB_CREATED_NOT_OPENED => ("{name}을(를) 만들었지만 아직 열지 못했습니다.", "{name} was created but could not open yet.", "{name} 已创建，但暂时无法打开。"),
        SB_COLLAPSE => ("봇 접기", "Collapse Bots", "折叠机器人"),
        SB_EXPAND => ("봇 펼치기", "Expand Bots", "展开机器人"),
        SB_SEARCH => ("봇 검색", "Search bots", "搜索机器人"),
        SB_CLEAR_SEARCH => ("검색 지우기", "Clear search", "清除搜索"),
        SB_NO_MATCHES => ("일치하는 봇이 없습니다", "No matches", "没有匹配项"),
        SB_NEW_MENU => ("새 봇 또는 그룹", "New bot or group", "新建机器人或群组"),
        SB_NEW_BOT => ("새 봇", "New bot", "新机器人"),
        SB_BROWSE_TEMPLATES => ("템플릿 둘러보기", "Browse templates", "浏览模板"),
        SB_IMPORT => ("다른 앱에서 가져오기…", "Import from another app…", "从其他应用导入…"),
        SB_NEW_GROUP => ("새 그룹", "New group", "新建群组"),
        SB_NEW_FOLDER => ("새 폴더", "New folder", "新建文件夹"),
        SB_FOLDER_NAME_PLACEHOLDER => ("폴더 이름", "Folder name", "文件夹名称"),
        SB_CREATE_FOLDER_TITLE => ("새 폴더 만들기", "Create folder", "创建文件夹"),
        SB_CREATE_FOLDER_BTN => ("만들기", "Create", "创建"),
        SB_RENAME_FOLDER => ("폴더 이름 변경", "Rename folder", "重命名文件夹"),
        SB_DELETE_FOLDER => ("폴더 삭제", "Delete folder", "删除文件夹"),
        SB_DELETE_FOLDER_TITLE => ("{name} 폴더를 삭제할까요?", "Delete {name}?", "要删除 {name} 吗？"),
        SB_DELETE_FOLDER_BODY => ("폴더만 삭제되며 안의 봇과 그룹은 그대로 보존됩니다.", "Only the folder is removed. All bots and groups inside remain intact.", "仅移除文件夹。其中的所有机器人和群组都会保留。"),
        SB_DELETE_FOLDER_BTN => ("삭제", "Delete", "删除"),
        SB_MOVE_TO_FOLDER => ("폴더로 이동", "Move to folder", "移至文件夹"),
        SB_REMOVE_FROM_FOLDER => ("폴더에서 빼기", "Remove from folder", "从文件夹中移除"),
        SB_NO_FOLDERS => ("폴더 없음", "No folders", "没有文件夹"),
        SB_FOLDER_FOLD => ("{name} 폴더 접기", "Fold {name} folder", "折叠 {name} 文件夹"),
        SB_FOLDER_UNFOLD => ("{name} 폴더 펼치기", "Unfold {name} folder", "展开 {name} 文件夹"),
        SB_FOLDER_EMPTY => ("빈 폴더", "Empty folder", "空文件夹"),
        SB_EMPTY_TITLE => ("AI 팀원을 만나 보세요", "Meet your AI teammate", "认识你的 AI 队友"),
        SB_EMPTY_BODY => ("어디서든 물어보세요. 에이전트 여러 개를 돌리고 배운 것을 기억합니다.", "Ask from anywhere. It runs a fleet of agents and remembers what it learns.", "随处提问。它可以运行多个智能体，并记住学到的内容。"),
        SB_CREATE_A_BOT => ("봇 만들기", "Create a bot", "创建机器人"),
        SB_TEMPLATES => ("템플릿", "Templates", "模板"),
        SB_NEEDS_YOU_ONE => ("{n}건 확인 필요", "{n} needs you", "{n} 项需要你处理"),
        SB_NEEDS_YOU_MANY => ("{n}건 확인 필요", "{n} need you", "{n} 项需要你处理"),
        SB_WORKING => ("{n}개 진행 중", "{n} working", "{n} 个进行中"),
        SB_HOME_CHAT => ("홈 채팅", "Home Chat", "主聊天"),
        SB_FOLD => ("{name} 접기", "Fold {name}", "折叠 {name}"),
        SB_UNFOLD => ("{name} 펼치기", "Unfold {name}", "展开 {name}"),
        SB_BOT_SETTINGS => ("봇 설정…", "Bot settings…", "机器人设置…"),
        SB_PAUSE => ("봇 일시정지", "Pause bot", "暂停机器人"),
        SB_RESUME => ("봇 재개", "Resume bot", "恢复机器人"),
        SB_COPY_PATH => ("경로 복사", "Copy Path", "复制路径"),
        SB_DELETE => ("봇 삭제", "Delete bot", "删除机器人"),
        SB_DELETE_TITLE => ("{name}을(를) 삭제할까요?", "Delete {name}?", "要删除 {name} 吗？"),
        SB_DELETE_BODY => ("폴더는 {path}에 남고, SOUL과 메모리도 그대로 보존됩니다.", "Its folder stays at {path}, with its soul and memory.", "它的文件夹会保留在 {path}，其中包含它的灵魂与记忆。"),
        SB_RENAME => ("이름 변경", "Rename", "重命名"),
        SB_HIDE_BOT_WORKSPACES => ("봇 워크스페이스 숨기기", "Hide bot workspaces", "隐藏机器人工作区"),
        SB_OPEN => ("열기", "Open", "打开"),
        SB_RESTART_SESSION => ("세션 재시작", "Restart session", "重启会话"),
        SB_RENAME_CHAT => ("채팅 이름 변경", "Rename chat", "重命名聊天"),
        SB_REGENERATE_CHAT_TITLE => ("제목 다시 생성", "Regenerate title", "重新生成标题"),
        SB_CHAT_TITLE_PLACEHOLDER => ("채팅 제목", "Chat title", "聊天标题"),
        SB_DELETE_CHAT => ("채팅 삭제", "Delete chat", "删除聊天"),
        SB_MARK_READ => ("읽음으로 표시", "Mark Read", "标记为已读"),
        SB_MARK_UNREAD => ("읽지 않음으로 표시", "Mark Unread", "标记为未读"),
        SB_COLLAPSE_ALL => ("봇 모두 접기", "Collapse all bots", "折叠所有机器人"),
        SB_EXPAND_ALL => ("봇 모두 펼치기", "Expand all bots", "展开所有机器人"),
        SB_PAUSED_MATCHES => ("일시정지한 봇 {n}개 일치", "Paused matches: {n}", "已暂停的匹配项：{n}"),
        SB_SHOW => ("보기", "Show", "显示"),
        SB_REPLYING => ("답변 중", "Replying", "正在回复"),
        SB_REPLYING_IN => ("{place}에서 답변 중", "Replying in {place}", "正在 {place} 中回复"),
        SB_WAITING_FOR_YOU => ("답을 기다리는 중", "Waiting for you", "等待你处理"),
        SB_WAITING_COUNT => ("{n}개 대기", "{n} waiting", "{n} 个等待中"),
        SB_RUNNING_COUNT => ("{n}개 실행 중", "{n} running", "{n} 个运行中"),
        SB_SHOW_MORE => ("{n}개 더 보기", "Show {n} more", "再显示 {n} 个"),
        SB_SHOW_FEWER => ("적게 보기", "Show fewer", "收起"),
        SB_KIND_SIDE => ("사이드 채팅", "Side chat", "支线聊天"),
        SB_KIND_THREAD => ("외부 스레드", "Thread", "话题"),
        SB_FROM_CLOSED_CHAT => ("닫힌 채팅에서", "from closed chat", "来自已关闭的聊天"),
        SB_OPEN_HOME => ("{name}의 홈 열기", "Open {name}’s Home", "打开 {name} 的主页"),
        SB_NEEDS_HEADING_ONE => ("1건에 대응이 필요합니다", "1 thing needs you", "1 件事需要你处理"),
        SB_NEEDS_HEADING_MANY => ("{n}건에 대응이 필요합니다", "{n} things need you", "{n} 项需要你处理"),
        SB_REVIEW => ("검토", "Review", "评审"),
        SB_ASKS_QUESTION => ("답변을 기다리는 중", "Waiting for your answer", "等待你的回答"),
        SB_WANTS_APPROVAL => ("승인을 요청하는 중", "Wants your approval", "需要你批准"),
        SB_ASKED_ACCESS => ("접근 권한을 요청했습니다", "Asked for access", "请求访问权限"),
        SB_YOUR_CHAT => ("{name} 채팅", "Your chat with {name}", "你与 {name} 的聊天"),
        SB_MORE_ASKS => ("요청 {n}건 더 있음", "+{n} more", "+{n} 项"),
        SB_ITEMS_FLAGGED => ("사용자님을 위해 표시한 항목 {n}개", "Items it flagged for you: {n}", "它为你标记的事项：{n}"),
        SB_LIMIT_CONTINUES => ("{time}에 계속", "Continues at {time}", "将于 {time} 继续"),
        SB_LIMIT_HIT => ("한도 도달 · {time}에 초기화", "Hit limit · resets {time}", "已达上限 · {time} 重置"),
        SB_LIMIT_HIT_NO_TIME => ("한도 도달", "Hit limit", "已达上限"),
        SB_LIMIT_CONTINUES_TIP => ("{time}에 자동으로 계속", "Continues automatically at {time}", "将于 {time} 自动继续"),
        SB_LIMIT_HIT_TIP => ("{agent} 사용 한도 도달 · {time}에 초기화", "{agent} hit its usage limit · resets {time}", "{agent} 已达到使用上限 · {time} 重置"),
        SBO_TITLE => ("봇 옵션", "Bot options", "机器人选项"),
        SBO_TITLE_ACTIVE => ("봇 옵션 (필터 {n}개 켜짐)", "Bot options (filters active: {n})", "机器人选项（已启用筛选：{n}）"),
        SBO_SHOW_SECTION => ("표시", "Show", "显示"),
        SBO_BOTS => ("봇", "Bots", "机器人"),
        SBO_ALL_BOTS => ("전체 봇", "All bots", "所有机器人"),
        SBO_BOTS_SELECTED_COUNT => ("{n}개 선택", "{n} selected", "已选择 {n} 个"),
        SBO_SELECT_ALL => ("전체 선택", "Select all", "选择全部"),
        SBO_CLEAR_SELECTION => ("선택 해제", "Clear", "清除"),
        SBO_SORT_BY => ("정렬", "Sort by", "排序方式"),
        SBO_SORT_MANUAL => ("수동", "Manual", "手动"),
        SBO_SORT_MANUAL_DESC => ("저장된 순서로 표시합니다. 새 봇은 맨 위에 옵니다.", "Shown in saved order. New bots go on top.", "按保存的顺序显示。新机器人会排在顶部。"),
        SBO_SORT_SMART => ("에이전트 활동", "Agent Activity", "智能体活动"),
        SBO_SORT_SMART_DESC => ("확인이 필요한 봇, 그다음 최근 활동 순입니다.", "Bots that need you, then most recent activity.", "需要你处理的机器人优先，其次按最近活动排序。"),
        SBO_SORT_RECENT => ("최근", "Recent", "最近"),
        SBO_SORT_NAME => ("이름", "Name", "名称"),
        SBO_FILTERS => ("필터", "Filters", "筛选条件"),
        SBO_HIDE_PAUSED => ("일시정지한 봇 숨기기", "Hide paused bots", "隐藏已暂停的机器人"),
        SBO_HIDE_SLEEPING => ("잠든 워커 숨기기", "Hide sleeping workers", "隐藏休眠的工作者"),
        SBO_ALL_HIDDEN => ("모든 봇이 일시정지되어 숨겨졌습니다.", "All bots are paused and hidden.", "所有机器人都已暂停并被隐藏。"),
        SBO_FILTER_EMPTY => ("필터 조건에 맞는 봇이 없습니다.", "No bots match the current filter.", "没有符合当前筛选条件的机器人。"),
        SBO_SHOW_ALL_BOTS => ("전체 보기", "Show all", "显示全部"),
        BP_TABS => ("봇 패널", "Bot panel", "机器人面板"),
        BP_HOME => ("홈", "Home", "主页"),
        BP_CONNECTORS => ("커넥터", "Connectors", "连接器"),
        BP_CHATS => ("채팅", "Chats", "聊天"),
        BP_FILES => ("파일", "Files", "文件"),
        BP_IDLE => ("대기 중", "Idle", "空闲"),
        BP_SHARE_BOT => ("봇 공유…", "Share bot…", "分享机器人…"),
        BP_REPLYING => ("답하는 중…", "Replying…", "正在回复…"),
        BP_WAITING => ("답을 기다리는 중", "Waiting for you", "等待你处理"),
        BP_SAY_HI => ("{name}에게 인사해 보세요", "Say hi to {name}", "跟 {name} 打个招呼"),
        BP_FOLD => ("{name} 접기", "Fold {name}", "折叠 {name}"),
        BP_UNFOLD => ("{name} 펼치기", "Unfold {name}", "展开 {name}"),
        BP_RUNNING_COUNT => ("{n}개 실행 중", "{n} running", "{n} 个运行中"),
        BP_MORE => ("더 보기", "More", "更多"),
        BP_SETTINGS_TITLE => ("봇 설정", "Bot settings", "机器人设置"),
        SV_SETTINGS => ("설정", "Settings", "设置"),
        SV_BACK_SETTINGS => ("설정으로 돌아가기", "Back to Settings", "返回设置"),
        SV_AGENT_GROUP => ("에이전트", "Agent", "智能体"),
        SV_AGENT_MODEL => ("에이전트와 모델", "Agent and model", "智能体和模型"),
        SV_DEFAULT_MODEL => ("기본 모델", "Default model", "默认模型"),
        SV_PERMISSIONS => ("권한", "Permissions", "权限"),
        SV_COMPUTER => ("컴퓨터", "Computer", "电脑"),
        SV_ACTIVE => ("활성", "Active", "当前"),
        SV_ACTIVE_DESC => ("메시지에 답하고 자동화를 실행합니다", "Answers messages and runs automations", "回复消息并运行自动化"),
        SV_PROJECT_GROUP => ("프로젝트", "Project", "项目"),
        SV_LINKED_PROJECT => ("연결된 프로젝트", "Linked project", "关联项目"),
        SV_LINKED_PROJECT_DESC => ("선택 사항입니다. 연결하지 않으면 프로젝트 없이 자체 폴더로 동작합니다.", "Optional. Without one, the bot runs in its own folder.", "可选。未关联时，机器人会在自己的文件夹中运行。"),
        SV_SCHEDULE => ("일정", "Schedule", "日程"),
        SV_LOOK_AROUND => ("둘러보기", "Look around", "巡视"),
        SV_MEMORY_UPKEEP => ("메모리 관리", "Memory upkeep", "记忆维护"),
        SV_SCHEDULES => ("예약 작업", "Scheduled tasks", "计划任务"),
        SV_EVERY_MINUTES => ("{n}분마다", "Every {n} minutes", "每 {n} 分钟"),
        SV_EVERY_HOURS => ("{n}시간마다", "Every {n} hours", "每 {n} 小时"),
        SV_EVERY_DAYS => ("{n}일마다", "Every {n} days", "每 {n} 天"),
        SV_WEEKDAYS => ("평일만", "Weekdays only", "仅限工作日"),
        SV_OFF => ("꺼짐", "Off", "关闭"),
        SV_SOUL_MEMORY => ("소울과 메모리", "Soul and memory", "灵魂与记忆"),
        SV_SOUL => ("소울", "Soul", "灵魂"),
        SV_MEMORY => ("메모리", "Memory", "记忆"),
        SV_ACCESS => ("접근", "Access", "权限"),
        SV_CONNECTORS => ("커넥터", "Connectors", "连接器"),
        SV_WHO_CAN_ASK => ("물어볼 수 있는 사람", "Who can ask", "谁可以提问"),
        SV_ONLY_YOU => ("나만", "Only you", "仅你"),
        SV_PEOPLE => ("{n}명", "{n} people", "{n} 人"),
        SV_TOOLS => ("도구", "Tools", "工具"),
        SV_SKILLS => ("스킬", "Skills", "技能"),
        SV_NONE => ("없음", "None", "无"),
        SV_COUNT => ("{n}개", "{n} total", "共 {n} 个"),
        SV_SHARING => ("공유", "Sharing", "共享"),
        SV_SHARING_DESC => ("내보내기와 가져오기", "Export and import", "导出与导入"),
        SV_SHARE => ("공유", "Share", "分享"),
        SV_NOTIFICATIONS => ("알림", "Notifications", "通知"),
        SV_NOTIFY_PERMISSION => ("승인 필요", "Needs permission", "需要授权"),
        SV_NOTIFY_PERMISSION_DESC => ("봇이나 워커가 승인을 기다릴 때", "When the bot or a worker needs your approval.", "当机器人或工作者需要你批准时。"),
        SV_NOTIFY_COMPLETE => ("작업 완료", "Task complete", "任务完成"),
        SV_NOTIFY_COMPLETE_DESC => ("스레드, 자동화, 워커가 끝났을 때", "When a thread, automation or worker finishes.", "当对话、自动化或工作者完成时。"),
        SV_NOTIFY_FAILED => ("끝내지 못함", "Could not finish", "未能完成"),
        SV_NOTIFY_FAILED_DESC => ("실행이 실패하거나 중단됐을 때", "When a run fails or stops.", "运行失败或停止时。"),
        SV_AGENT_DESC => ("봇 대화와 자동화에 씁니다. 에이전트나 모델, 추론 강도를 바꿔도 기존 대화 기록은 그대로 유지됩니다.", "Used for bot conversations and automations. Changing the agent, model, or effort keeps your existing chat history in place.", "用于机器人对话和自动化。更改智能体、模型或推理强度时，现有聊天历史会保留。"),
        BOT_QUEUE_FOLLOW_UPS => ("봇 작업 중 추가 메시지 대기열에 넣기", "Queue follow-ups while a bot works", "机器人工作时将后续消息排队"),
        BOT_QUEUE_FOLLOW_UPS_DESC => ("봇이 작업을 마칠 때까지 기다렸다가 보냅니다. 끄면 다음 단계에서 바로 반영합니다.", "Wait until the bot finishes. When off, it reads follow-ups at its next step.", "等机器人完成后再发送。关闭后，它会在下一步读取后续消息。"),
        SV_PERMISSIONS_FOOT => ("새 세션의 시작 권한입니다. 그 밖의 일은 세션에서 묻습니다.", "The starting permission for new sessions. Anything beyond it asks in the session.", "新会话的初始权限。超出此权限的操作会在会话中询问。"),
        SV_THIS_COMPUTER => ("이 컴퓨터", "This computer", "此电脑"),
        SV_PAIRED_SERVER => ("페어링된 서버 · 이 봇의 채팅, 도구, 자동화를 실행합니다", "Paired server · runs this bot’s chats, tools and automations", "已配对的服务器 · 运行此机器人的聊天、工具和自动化"),
        SV_FOLDER => ("폴더", "Folder", "文件夹"),
        SV_COPY_PATH => ("경로 복사", "Copy path", "复制路径"),
        SV_PATH_COPIED => ("경로를 복사했습니다", "Path copied", "路径已复制"),
        SV_COMPUTER_FOOT => ("커넥터, 도구, 파일은 이 컴퓨터에 있습니다.", "Its connectors, tools and files live on this computer.", "它的连接器、工具和文件位于此电脑上。"),
        SV_COMPUTER_HOST_FOOT => ("커넥터, 도구, 파일은 {host}에 있습니다.", "Its connectors, tools and files live on {host}.", "它的连接器、工具和文件位于 {host} 上。"),
        SV_LOOK_SHORT_4H => ("4시간", "4h", "4 小时"),
        SV_LOOK_SHORT_2H => ("2시간", "2h", "2小时"),
        SV_LOOK_SHORT_TWICE => ("하루 두 번", "Twice a day", "每天两次"),
        SV_LOOK_SHORT_MORNINGS => ("매일 아침", "Mornings", "每天早上"),
        SV_LOOK_EVERY_4H => ("4시간마다, 오전 8시부터 오후 8시까지", "Every 4 hours, 8 AM to 8 PM", "每 4 小时一次，上午 8 点至晚上 8 点"),
        SV_LOOK_EVERY_2H => ("2시간마다, 오전 8시부터 오후 8시까지", "Every 2 hours, 8 AM to 8 PM", "每 2 小时一次，上午 8 点至晚上 8 点"),
        SV_LOOK_EVERY_TWICE => ("하루 두 번, 오전 8시와 오후 1시", "Twice a day, 8 AM and 1 PM", "每天两次，上午 8 点和下午 1 点"),
        SV_LOOK_EVERY_MORNINGS => ("매일 아침 8시", "Each morning at 8 AM", "每天上午 8 点"),
        SV_LOOK_ON_DESC => ("연결된 앱과 프로젝트를 읽고 다음 할 일을 제안합니다. 읽기만 하며 글을 올리거나 파일을 바꾸지 않습니다.", "Reads connected apps and projects to suggest next steps. Read-only; it can’t post or change files.", "读取已连接的应用和项目并建议后续步骤。只读；无法发布内容或更改文件。"),
        SV_HOW_OFTEN => ("얼마나 자주", "How often", "频率"),
        SV_LOOK_FOCUS => ("찾을 것", "Look for", "巡视重点"),
        SV_LOOK_FOCUS_PLACEHOLDER => ("나를 기다리는 PR, #eng 질문, 이번 주 마감 이슈", "PRs waiting on me, questions in #eng, issues due this week", "等我处理的 PR、#eng 中的问题、本周到期的议题"),
        SV_LOOK_FOCUS_DESC => ("선택 사항입니다. 비워 두면 나를 기다리는 모든 것을 찾습니다.", "Optional. Leave empty to look for anything waiting on you.", "可选。留空则留意所有等待你处理的内容。"),
        SV_LAST_LOOKED => ("마지막 둘러보기", "Last looked", "上次巡视"),
        SV_LOOK_NOT_YET => ("아직 없습니다. 첫 둘러보기는 다음 예정 시각에 옵니다.", "Not yet. The first look comes at the next set time.", "尚未巡视。首次巡视将在下一个设定时间进行。"),
        SV_LOOK_SUGGESTIONS => ("제안 {n}개", "Suggestions: {n}", "建议：{n}"),
        SV_WHILE_RUNNING => ("이 컴퓨터에서 Krill이 실행 중이어야 합니다.", "Krill must be running on this computer.", "Krill 必须在此电脑上运行。"),
        SV_LOOK_NOW => ("지금 둘러보기", "Look now", "立即巡视"),
        SV_LOOKING => ("둘러보는 중…", "Looking…", "正在巡视…"),
        SV_TIDY_SHORT_NIGHT => ("매일 밤", "Nightly", "每晚"),
        SV_TIDY_SHORT_WEEK => ("주간", "Weekly", "每周"),
        SV_TIDY_EVERY_NIGHT => ("매일 새벽 3시 이후", "Each night after 3 AM", "每晚凌晨 3 点后"),
        SV_TIDY_EVERY_WEEK => ("일주일에 한 번, 새벽 3시 이후", "Once a week, after 3 AM", "每周一次，凌晨 3 点后"),
        SV_TIDY_NIGHT_LINE => ("매일 새벽 3시 이후, 또는 이 컴퓨터가 깨어난 후", "Each night after 3 AM, or once this computer is awake", "每晚凌晨 3 点之后，或这台电脑唤醒后"),
        SV_TIDY_WEEK_LINE => ("일주일에 한 번 새벽 3시 이후, 또는 이 컴퓨터가 깨어난 후", "Once a week after 3 AM, or once this computer is awake", "每周一次，凌晨 3 点之后，或这台电脑唤醒后"),
        SV_LAST_TIDIED_WHEN => ("마지막 정리 {when}", "last tidied {when}", "上次整理：{when}"),
        SV_TIDY_TURNED_OFF => ("정리가 10번 연속 실패해 꺼졌습니다.", "Turned off after 10 tidy-ups in a row failed.", "连续 10 次整理失败后已关闭。"),
        SV_TIDY_ON_DESC => ("반복된 줄을 합치고 오래된 줄을 memory/archive 파일로 옮깁니다. 메모리 파일만 바꾸며 글을 올리거나 프로젝트를 건드리지 않습니다.", "Merges repeats and moves old lines to a memory/archive file. Changes memory files only; it can’t post or touch projects.", "合并重复行，并将旧行移至 memory/archive 文件。它只会更改记忆文件；无法发布内容或改动项目。"),
        SV_TIDY_EVERY_DESC => ("그 시간에 이 컴퓨터가 잠자기 상태이면 깨어난 후 실행됩니다.", "If this computer is asleep then, it runs once it is awake.", "如果届时此电脑正在休眠，它会在唤醒后运行。"),
        SV_LAST_TIDIED => ("마지막 정리", "Last tidied", "上次整理"),
        SV_TIDY_CHANGES => ("변경 {n}개", "Changes: {n}", "更改：{n}"),
        SV_TIDY_REVIEW => ("검토", "Review", "评审"),
        SV_TIDY_NEVER => ("아직 없습니다. 첫 정리는 다음 새벽 3시 이후에 옵니다.", "Not yet. The first comes after the next 3 AM.", "尚未整理。首次整理将在下一个凌晨 3 点后进行。"),
        SV_TIDY_NOW => ("지금 정리", "Tidy now", "立即整理"),
        SV_TIDYING => ("정리하는 중…", "Tidying…", "正在整理…"),
        SV_TIDY_REVIEW_TITLE_NIGHT => ("어젯밤 정리", "Last night’s tidy-up", "昨晚的整理"),
        SV_TIDY_REVIEW_TITLE => ("마지막 정리", "Last tidy-up", "上次整理"),
        SV_TIDY_TIDIED => ("정리함", "Tidied", "已整理"),
        SV_TIDY_MERGED => ("반복된 줄 {n}개를 합쳤습니다", "Merged repeated lines: {n}", "合并重复行：{n}"),
        SV_TIDY_MOVED => ("오래된 줄 {n}개를 memory/{file}로 옮겼습니다", "Moved old lines to memory/{file}: {n}", "已将旧行移至 memory/{file}：{n}"),
        SV_TIDY_UNDONE => ("되돌렸습니다: MEMORY.md가 이 정리 전으로 돌아갔습니다.", "Undone: MEMORY.md is back as it was before this tidy-up.", "已撤销：MEMORY.md 已恢复到本次整理之前的状态。"),
        SV_TIDY_UNDO_NOTE => ("되돌리기는 MEMORY.md를 이 정리 전으로 한 번에 돌립니다. 아카이브에 옮긴 사본은 남습니다.", "Undo puts MEMORY.md back as it was before this tidy-up, all at once. The copies in the archive stay.", "撤销会一次性将 MEMORY.md 恢复到本次整理之前的状态。归档中的副本会保留。"),
        SV_TIDY_UNDO_ALL => ("정리 되돌리기", "Undo tidy-up", "撤销整理"),
        SV_TIDY_OPEN_HISTORY => ("기록 열기", "Open history", "打开历史记录"),
        SV_TIDY_DONE => ("완료", "Done", "完成"),
        SV_ITEMS => ("항목", "Items", "事项"),
        SV_STALE_SHORT => ("오래됨 기준", "Stale after", "无活动期限"),
        SV_STALE_TITLE => ("항목을 오래됨으로 표시하는 기간", "Mark items stale after", "多久后将事项标记为长期无活动"),
        SV_STALE_DAYS => ("{days}일", "{days} days", "{days} 天"),
        SV_STALE_NEVER => ("안 함", "Never", "从不"),
        SV_MEMORY_FILES => ("파일 {n}개", "Files: {n}", "文件：{n}"),
        SV_YOU_AND_OTHERS => ("나 외 {n}명", "You and {n} more", "你和另外 {n} 人"),
        SV_REQUESTS => ("요청 {n}개", "Requests: {n}", "请求：{n}"),
        SV_SAVING => ("저장하는 중…", "Saving…", "保存…"),
        SV_UNSAVED => ("저장 안 됨", "Unsaved", "未保存"),
        SV_SAVED => ("저장됨", "Saved", "已保存"),
        SV_SAVE => ("저장", "Save", "保存"),
        SV_EDIT => ("편집", "Edit", "编辑"),
        SV_FORGET => ("잊기", "Forget", "忘记"),
        SV_REMOVE => ("제거", "Remove", "移除"),
        SV_SOUL_READ => ("읽기", "Read", "读"),
        SV_SOUL_EDIT => ("편집", "Edit", "编辑"),
        SV_SOUL_STATS => ("{lines}줄 · {words}단어", "Lines: {lines} · Words: {words}", "行数：{lines} · 字数：{words}"),
        SV_SOUL_HINT => ("두 번 클릭해 편집", "Double-click to edit", "双击以编辑"),
        SV_MEMORY_FACTS => ("아는 것", "What it knows", "它知道的事"),
        SV_MEMORY_HISTORY => ("기록", "History", "历史记录"),
        SV_MEMORY_ADD_PLACEHOLDER => ("새로 기억할 것…", "Remember something new…", "记住新的内容…"),
        SV_MEMORY_FILE => ("MEMORY.md", "MEMORY.md", "MEMORY.md"),
        SV_MEMORY_LINES => ("{n} / {cap}줄", "{n} / {cap} lines", "{n} / {cap} 行"),
        SV_MEMORY_EMPTY => ("저장된 사실이 아직 없습니다.", "No facts saved yet.", "还没有保存任何记忆。"),
        SV_MEMORY_SOURCE => ("{source}에서", "From {source}", "来自 {source}"),
        SV_TODAY => ("오늘", "Today", "今天"),
        SV_SHORT_DATE => ("{mon} {d}일", "{mon} {d}", "{mon}{d}日"),
        SV_MONTHS => ("1월,2월,3월,4월,5월,6월,7월,8월,9월,10월,11월,12월", "Jan,Feb,Mar,Apr,May,Jun,Jul,Aug,Sep,Oct,Nov,Dec", "1月,2月,3月,4月,5月,6月,7月,8月,9月,10月,11月,12月"),
        SV_YESTERDAY => ("어제", "Yesterday", "昨天"),
        SV_HIST_EMPTY => ("아직 변경이 없습니다.", "No changes yet.", "还没有更改。"),
        SV_HIST_UNDO => ("되돌리기", "Undo", "撤销"),
        SV_HIST_TIDIED => ("{n}줄을 정리했습니다", "Tidied lines: {n}", "已整理行数：{n}"),
        SV_HIST_ADDED => ("추가: {fact}", "Added: {fact}", "已添加：{fact}"),
        SV_HIST_EDITED => ("편집: {fact}", "Edited: {fact}", "已编辑：{fact}"),
        SV_HIST_FORGOT => ("잊음: {fact}", "Forgot: {fact}", "已忘记：{fact}"),
        SV_HIST_ADDED_MANY => ("{n}줄을 추가했습니다", "Added {n} lines", "已添加 {n} 行"),
        SV_HIST_FORGOT_MANY => ("{n}줄을 잊었습니다", "Forgot {n} lines", "已忘记 {n} 行"),
        SV_HIST_CHANGED_MANY => ("{n}줄을 바꿨습니다", "Changed {n} lines", "已更改 {n} 行"),
        SV_HIST_BY_TIDY => ("정리 · 되돌리면 이 정리의 MEMORY.md 변경이 모두 돌아갑니다", "Tidy-up · Undo puts back all of its MEMORY.md changes", "整理 · 撤销会还原它对 MEMORY.md 的全部更改"),
        SV_HIST_BY_UNDO => ("되돌리기", "Undo", "撤销"),
        SV_HIST_BY_OWNER => ("나, 설정에서", "You, in Settings", "你（设置）"),
        SV_HIST_BY_CHAT => ("채팅", "A chat", "某个聊天"),
        SV_HIST_SECRET => ("{author} · 시크릿이 있어 되돌릴 수 없습니다", "{author} · Can’t be undone: it held a secret", "{author} · 无法撤销：其中包含机密信息"),
        SV_TOPIC_FILES => ("주제 파일", "Topic files", "主题文件"),
        SV_TOPIC_FILE => ("memory/{topic}.md", "memory/{topic}.md", "memory/{topic}.md"),
        SV_TOOLS_ADD => ("도구 추가", "Add a tool", "添加工具"),
        SV_WHO_HEADING => ("{name}에게 물어볼 수 있는 사람", "Who can ask {name}", "谁可以向 {name} 提问"),
        SV_WHO_SUMMARY_ONLY => ("나만 {name}에게 물어볼 수 있습니다.", "Only you can ask {name}.", "只有你可以向 {name} 提问。"),
        SV_WHO_SUMMARY_ONE => ("나와 {person}이(가) {name}에게 물어볼 수 있습니다.", "You and {person} can ask {name}.", "你和 {person} 可以向 {name} 提问。"),
        SV_WHO_SUMMARY_SOME => ("나, {people}, {last}이(가) {name}에게 물어볼 수 있습니다.", "You, {people} and {last} can ask {name}.", "你、{people} 和 {last} 可以向 {name} 提问。"),
        SV_WHO_SUMMARY_MANY => ("나 외 {n}명이 {name}에게 물어볼 수 있습니다.", "You and {n} other people can ask {name}.", "你和另外 {n} 人可以向 {name} 提问。"),
        SV_WHO_CONTROL_NONE => ("추가한 사람은 {name}을(를) 통해 이 컴퓨터에서 나를 대신해 명령을 실행하고, 파일을 열거나 바꾸고, 연결된 내 계정을 쓸 수 있습니다.", "Anyone you add can use {name} to work on this computer as you: run commands, open and change files, and use your connected accounts.", "你添加的任何人都能以你的身份使用 {name} 在此电脑上工作：运行命令、打开和更改文件，并使用你已连接的账户。"),
        SV_WHO_CONTROL_MANY => ("이들은 {name}을(를) 통해 이 컴퓨터에서 나를 대신해 명령을 실행하고, 파일을 열거나 바꾸고, 연결된 내 계정을 쓸 수 있습니다.", "They can use {name} to work on this computer as you: run commands, open and change files, and use your connected accounts.", "他们能以你的身份使用 {name} 在此电脑上工作：运行命令、打开和更改文件，并使用你已连接的账户。"),
        SV_WHO_YOU => ("나", "You", "你"),
        SV_WHO_OWNER => ("소유자", "Owner", "所有者"),
        SV_WHO_ADVICE => ("공유하기 전에", "Before you share", "分享之前"),
        SV_WHO_FIX_ONLY_ME => ("{name}을(를) 나만 쓰기", "Keep {name} to yourself", "仅自己使用 {name}"),
        SV_WHO_FIX_ONLY_ME_DETAIL => ("여기에 추가한 사람을 지웁니다.", "Removes the people you added here.", "移除此处你添加的人员。"),
        SV_WHO_FIX_ONLY_ME_ACTION => ("나만 남기기", "Keep only me", "仅保留我"),
        SV_WHO_FIX_ASK => ("새 대화를 승인 요청으로 시작", "Start new conversations in Ask for approval", "让新对话以“请求批准”模式开始"),
        SV_WHO_FIX_ASK_DETAIL => ("{name}이(가) 더 많은 작업 전에 묻습니다. 요청한 사람이 승인할 수 있습니다. 이미 열린 대화는 권한을 유지합니다.", "{name} asks before more of its work. Whoever asked can still approve. Conversations already open keep their permission.", "{name} 会在更多操作前先征求批准。提问的人仍可批准。已打开的对话保留原有权限。"),
        SV_WHO_FIX_ASK_ACTION => ("전환", "Switch", "切换"),
        SV_TOPIC_BYTES => ("{n}바이트", "{n} B", "{n} 字节"),
        SV_NO_CONNECTORS => ("아직 커넥터가 없습니다", "No connectors yet", "还没有连接器"),
        SV_NO_CONNECTORS_DESC => ("Slack, Telegram, Discord 등을 연결하면 사람들이 {name}에게 물어볼 수 있습니다.", "Connect Slack, Telegram, Discord and more so people can ask {name}.", "连接 Slack、Telegram、Discord 等应用，让人们可以向 {name} 提问。"),
        SV_SKILLS_DESC => ("이 봇을 만들 때 고른 스킬입니다. 봇 폴더의 skills에 있습니다.", "The skills picked when this bot was made. They live in its folder’s skills.", "创建此机器人时选择的技能，存放在其文件夹的 skills 目录中。"),
        SV_SHARE_FILE => ("파일로 공유", "Share as a file", "作为文件共享"),
        SV_SHARE_FILE_DESC => ("파일을 받은 누구나 사본을 만들 수 있습니다.", "Anyone with the file can make a copy.", "任何拥有该文件的人都可以创建副本。"),
        SV_SHARE_BOT => ("봇 공유…", "Share bot…", "分享机器人…"),
        SV_IMPORT_FILE => ("파일에서 봇 가져오기…", "Import a bot from a file…", "从文件导入机器人…"),
        SV_LOOK_EVERY_DESC => ("한 번 둘러볼 때마다 짧은 채팅처럼 {agent} 플랜을 사용합니다.", "Each look uses your {agent} plan, like a short chat.", "每次巡视都会像一次简短聊天一样使用你的 {agent} 套餐。"),
        SV_SKILLS_OWN => ("{name}의 자체 스킬", "{name}’s own skills", "{name} 自己的技能"),
        SV_SKILLS_NONE_DESC => ("아직 이 봇에 추가된 스킬이 없습니다. 봇 폴더의 skills 디렉터리에 스킬을 두면 다음 채팅부터 불러옵니다.", "No skills in this bot yet. Add skills to its folder’s skills directory and they load in the next chat.", "此机器人还没有技能。将技能添加到其文件夹的 skills 目录后，它们会在下次聊天中加载。"),
        SV_SHARING_OFF => ("꺼짐", "Off", "关闭"),
        SV_RENAME_HINT => ("이름 편집", "Rename bot", "重命名机器人"),
        SV_CHANGE_PICTURE => ("사진 변경", "Change picture", "更换头像"),
        SV_OPEN_CHAT_WITH_BOT => ("{bot} 대화 열기", "Open chat with {bot}", "打开与 {bot} 的聊天"),
        TPL_COMES_WITH_INFO => ("템플릿으로 봇을 만들 때 함께 포함되는 스킬, 일정, 이벤트, 커넥터입니다.", "Skills, schedules, events and connectors included when you create a bot from this template.", "使用此模板创建机器人时包含的技能、计划、事件和连接器。"),
        BP_SEARCH_CHATS => ("채팅 검색", "Search chats", "搜索聊天"),
        BP_NEW_CHAT => ("새 채팅", "New chat", "新聊天"),
        BP_NO_CHATS => ("아직 채팅이 없습니다.", "No chats yet.", "还没有聊天。"),
        BP_NO_CHAT_MATCH => ("맞는 채팅이 없습니다.", "No chats match.", "没有匹配的聊天。"),
        BP_DELETE => ("봇 삭제…", "Delete bot…", "删除机器人…"),
        TPL_TITLE => ("봇 템플릿", "Bot templates", "机器人模板"),
        TPL_NEEDS_SETUP => ("설정 필요", "Needs setup", "需要设置"),
        TPL_BLANK => ("빈 봇", "Blank bot", "空白机器人"),
        TPL_CLOSE => ("닫기", "Close", "关闭"),
        TPL_SEARCH => ("템플릿 검색", "Search templates", "搜索模板"),
        TPL_USE => ("사용", "Use", "使用"),
        TPL_USE_NAMED => ("{name} 사용", "Use {name}", "使用 {name}"),
        TPL_USE_TEMPLATE => ("템플릿 사용…", "Use template…", "使用模板…"),
        TPL_IN_ITS_CHAT => ("{name}의 채팅", "{name} in its chat", "在 {name} 的聊天中"),
        TPL_FIRST => ("처음 하는 일", "What it does first", "它首先会做什么"),
        TPL_NO_MATCH => ("“{query}”에 맞는 템플릿이 없습니다", "No templates match “{query}”", "没有与“{query}”匹配的模板"),
        TPL_NO_MATCH_HINT => ("빈 봇을 만들고 첫 대화에서 무엇을 할지 알려 주세요.", "Start a blank bot and tell it what it’s for in its first chat.", "新建一个空白机器人，在首次聊天中告诉它要做什么。"),
        TPL_BLANK_FOR => ("“{query}”용 빈 봇", "Blank bot for “{query}”", "为“{query}”创建空白机器人"),
        TPL_BY_KRILL => ("{category} · Krill 기본 템플릿", "{category} · by Krill", "{category} · Krill 出品"),
        SUBTITLE => ("자율 에이전트, 인박스, 메모리, 커넥터, MCP 도구를 한곳에서 관리합니다.", "Manage autonomous bots, inbox items, memory, connectors, and MCP tools.", "管理自主机器人、收件箱事项、记忆、连接器和 MCP 工具。"),
        CLOSE => ("닫기", "Close", "关闭"),
        REFRESH => ("새로고침", "Refresh", "刷新"),
        LOADING => ("봇 정보를 불러오는 중…", "Loading bots…", "正在加载机器人…"),
        RETRY => ("다시 시도", "Retry", "重试"),
        UNSUPPORTED_TITLE => ("이 컴퓨터의 Krill은 봇을 지원하지 않습니다", "Krill on this computer does not support bots", "此电脑上的 Krill 不支持机器人"),
        UNSUPPORTED_DESC => ("{host}의 Krill {version}은 봇 기능이 들어가기 전 버전입니다. 그 컴퓨터의 Krill을 업데이트하면 쓸 수 있습니다.", "{host} runs Krill {version}, which predates bots. Update Krill on that computer to use them.", "{host} 上运行的 Krill {version} 早于机器人功能。请更新那台电脑上的 Krill 以使用此功能。"),
        UNSUPPORTED_DESC_NO_VERSION => ("{host}의 Krill은 봇 기능이 들어가기 전 버전입니다. 그 컴퓨터의 Krill을 업데이트하면 쓸 수 있습니다.", "{host} runs a Krill version that predates bots. Update Krill on that computer to use them.", "{host} 上运行的 Krill 版本早于机器人功能。请更新那台电脑上的 Krill 以使用此功能。"),
        UNSUPPORTED_OPEN_UPDATE => ("원격 설정에서 업데이트", "Update in Remote settings", "在远程设置中更新"),
        SAVE => ("저장", "Save", "保存"),
        SAVED => ("저장했습니다.", "Saved.", "已保存。"),
        CANCEL => ("취소", "Cancel", "取消"),
        BACK => ("뒤로", "Back", "返回"),
        SEARCH_PLACEHOLDER => ("봇 또는 템플릿 검색…", "Search bots or templates…", "搜索机器人或模板…"),
        DAEMON_UNAVAILABLE => ("봇 서비스를 사용하려면 Krill 데몬이 실행 중이어야 합니다.", "Krill daemon must be running to manage bots.", "必须运行 Krill 守护进程才能管理机器人。"),
        CHAT_RESUME_FAILED => ("봇 채팅을 재개하지 못했습니다.", "Could not resume the bot chat.", "无法恢复机器人聊天。"),
        NEW_BOT => ("+ 새 봇", "+ New Bot", "+ 新建机器人"),
        IMPORT => ("가져오기", "Import", "导入"),
        NO_BOTS_TITLE => ("아직 만든 봇이 없습니다", "No bots yet", "还没有机器人"),
        NO_BOTS_DESC => ("24개 기본 템플릿으로 바로 시작하거나 커스텀 봇을 만들고, 기존 Orca·OpenClaw·Hermes·OpenBot 봇을 가져올 수 있습니다.", "Start from 24 built-in templates, build a custom bot, or import bots from Orca, OpenClaw, Hermes, or OpenBot.", "从 24 个内置模板开始、创建自定义机器人，或从 Orca、OpenClaw、Hermes 或 OpenBot 导入机器人。"),
        CREATE_FIRST_BOT => ("첫 봇 만들기", "Create your first bot", "创建你的第一个机器人"),
        NEEDS_YOU_BADGE => ("확인 {n}", "{n} needs you", "{n} 项需要你处理"),
        PENDING_ACCESS_BADGE => ("승인 대기 {n}", "{n} access", "{n} 项访问请求"),
        PAUSED_BADGE => ("일시정지", "Paused", "已暂停"),
        ACTIVE_BADGE => ("활성", "Active", "当前"),
        OPEN_CHAT => ("채팅 열기", "Open Chat", "打开聊天"),
        OPENING_CHAT => ("여는 중…", "Opening…", "正在打开…"),
        EXPORT_ZIP => ("내보내기 (.zip)", "Export .zip", "导出 .zip"),
        DELETE_BOT => ("삭제", "Delete", "删除"),
        DELETE_BOT_CONFIRM => ("다시 눌러 삭제", "Click again to delete", "再次点击即可删除"),
        PAUSE_BOT => ("일시정지", "Pause", "暂停"),
        RESUME_BOT => ("재개", "Resume", "恢复"),
        TAB_ITEMS => ("항목 인박스", "Items Inbox", "事项收件箱"),
        TAB_SOUL_MEMORY => ("소울 · 메모리", "Soul & Memory", "灵魂与记忆"),
        TAB_CONNECTORS => ("커넥터 · 접근", "Connectors & Access", "连接器与权限"),
        TAB_TOOLS_SHARING => ("도구 · 공유", "Tools & Sharing", "工具与共享"),
        CREATE_DESC => ("이름과 기억, 자동화를 가진 AI 동료입니다. 정한 폴더에서 일합니다.", "Your AI teammate, with a name, memory and automations. It works in the folder you pick.", "你的 AI 队友，具备名称、记忆和自动化。它会在你选择的文件夹中工作。"),
        MODEL_DEFAULT => ("기본값", "Default", "默认"),
        MODELS_LOADING => ("모델 목록을 불러오는 중…", "Loading models…", "正在加载模型…"),
        TEMPLATES_HEADING => ("기본 템플릿 ({n})", "Built-in templates ({n})", "内置模板（{n}）"),
        CAT_ALL => ("전체", "All", "全部"),
        CAT_CODING => ("코딩", "Coding", "编程"),
        CAT_RELEASES => ("릴리스", "Releases", "版本发布"),
        CAT_SUPPORT => ("지원", "Support", "支持"),
        CAT_PLANNING => ("기획", "Planning", "规划"),
        CAT_OPS => ("운영", "Ops", "运维"),
        CAT_PERSONAL => ("개인", "Personal", "个人"),
        USE_TEMPLATE => ("선택", "Select", "选择"),
        FIELD_NAME => ("봇 이름", "Bot name", "机器人名称"),
        FIELD_NAME_PLACEHOLDER => ("봇 이름을 정하세요", "Name your bot", "为你的机器人命名"),
        FIELD_DESCRIPTION => ("설명", "Description", "描述"),
        FIELD_DESCRIPTION_PLACEHOLDER => ("하는 일을 적으세요 (선택)", "Describe its job (optional)", "描述它的职责（可选）"),
        FIELD_EMOJI => ("이모지", "Emoji", "表情符号"),
        FIELD_EMOJI_PLACEHOLDER => ("예: 🤖", "e.g. 🤖", "例如：🤖"),
        FIELD_MODEL => ("모델", "Model", "模型"),
        FIELD_MODEL_PLACEHOLDER => ("모델 ID, 예: claude-opus-5-5", "Model id, e.g. claude-opus-5-5", "模型 ID，例如 claude-opus-5-5"),
        FIELD_WORKSPACE => ("작업 폴더", "Workspace folder", "工作区文件夹"),
        FIELD_WORKSPACE_PLACEHOLDER => ("비워 두면 봇 전용 폴더를 씁니다", "Blank uses the bot's own folder", "留空则使用机器人自己的文件夹"),
        CHOOSE_FOLDER => ("폴더 선택", "Choose folder", "选择文件夹"),
        CREATING => ("만드는 중…", "Creating…", "创建中…"),
        ERR_EMPTY_NAME => ("봇 이름을 입력하세요.", "Enter a bot name.", "请输入机器人名称。"),
        FILTER_ALL => ("전체", "All", "全部"),
        FILTER_NEEDS_YOU => ("확인 필요", "Needs You", "需要你"),
        FILTER_WORKING => ("진행 중", "Working", "工作中"),
        FILTER_WAITING => ("대기 중", "Waiting", "等待中"),
        FILTER_PLANNED => ("예정", "Planned", "已计划"),
        FILTER_DONE => ("완료", "Done", "完成"),
        FILTER_CANCELED => ("취소됨", "Canceled", "已取消"),
        NEW_ITEM_TITLE_PLACEHOLDER => ("새 작업이나 결정 사항 제목…", "New item title…", "新事项标题…"),
        NEW_ITEM_DESC_PLACEHOLDER => ("세부 맥락이나 완료 조건 (선택)…", "Details or done-means (optional)…", "详情或完成标准（可选）…"),
        ADD_ITEM_BTN => ("항목 추가", "Add Item", "添加事项"),
        ITEMS_EMPTY => ("표시할 항목이 없습니다.", "No items to show.", "没有可显示的事项。"),
        HM_STATUS_PLANNED => ("예정", "Planned", "已计划"),
        HM_STATUS_WORKING => ("진행 중", "In progress", "进行中"),
        HM_STATUS_WAITING => ("대기 중", "Waiting", "等待中"),
        HM_STATUS_NEEDS_YOU => ("확인 필요", "Needs you", "需要你处理"),
        HM_STATUS_DONE => ("완료", "Done", "完成"),
        HM_STATUS_CANCELED => ("취소됨", "Canceled", "已取消"),
        HM_GROUP_SNOOZED => ("미룸", "Snoozed", "已暂缓"),
        HM_GROUP_STALE => ("오래됨", "Stale", "已过时"),
        HM_GROUP_CLOSED => ("닫힘", "Closed", "已关闭"),
        HM_SHOW_MORE => ("{n}개 더 보기", "Show {n} more", "再显示 {n} 个"),
        HM_EMPTY_TITLE => ("아직 항목이 없습니다", "No items yet", "还没有事项"),
        HM_EMPTY_BODY => ("{bot}이(가) 일을 맡으면 무엇을 하고 있는지, 무엇이 필요한지와 함께 여기에 나타납니다.", "When {bot} takes on something for you, it shows up here with what it is doing and what it needs from you.", "当 {bot} 为你接手任务时，会在这里显示它正在做什么，以及需要你做什么。"),
        HM_ALL_CLEAR => ("확인할 항목이 없습니다", "Nothing needs you", "暂无事项需要你处理"),
        HM_NOTHING_NEEDS_YOU => ("확인할 항목이 없습니다.", "Nothing needs you.", "暂无事项需要你处理。"),
        HM_NOTHING_WORKING => ("진행 중인 항목이 없습니다.", "Nothing is in progress.", "没有正在进行的项目。"),
        HM_NOTHING_WAITING => ("대기 중인 항목이 없습니다.", "Nothing is waiting.", "没有等待中的项目。"),
        HM_CLEAR_FILTERS => ("필터 지우기", "Clear filters", "清除筛选"),
        HM_FILTER_LABEL => ("항목 필터", "Filter items", "筛选事项"),
        HM_FILTER_NEEDS_YOU => ("확인 필요만", "Needs you only", "仅显示需要你处理"),
        HM_FILTER_WORKING => ("진행 중만", "In progress only", "仅进行中"),
        HM_FILTER_WAITING => ("대기 중만", "Waiting only", "仅等待中"),
        HM_REMOVE_FILTER => ("{name} 필터 지우기", "Remove filter {name}", "移除筛选条件 {name}"),
        HM_DONE => ("완료", "Done", "完成"),
        HM_SNOOZE => ("미루기", "Snooze", "暂缓"),
        HM_MORE => ("더 보기", "More", "更多"),
        HM_CANCEL_ITEM => ("취소", "Cancel", "取消"),
        HM_CANCELED_ITEM => ("취소됨", "Canceled", "已取消"),
        HM_WAITING_ITEM => ("대기 중…", "Waiting…", "等待中…"),
        HM_SNOOZE_LATER => ("오늘 나중에", "Later today", "今天晚些时候"),
        HM_SNOOZE_IN_HOURS => ("{n}시간 뒤", "In {n} hours", "{n} 小时后"),
        HM_SNOOZE_TOMORROW => ("내일", "Tomorrow", "明天"),
        HM_SNOOZE_MONDAY => ("월요일", "Monday", "周一"),
        HM_SNOOZED_UNTIL => ("{when}까지 미룸", "Snoozed until {when}", "暂缓至 {when}"),
        HM_UNSNOOZE => ("미루기 해제", "Unsnooze", "取消暂缓"),
        HM_ROW_UNTIL => ("{when}까지", "until {when}", "直到 {when}"),
        HM_ITEM_SUB => ("항목 {n}", "Item {n}", "事项 {n}"),
        HM_ACTIVITY => ("활동", "Activity", "活动"),
        HM_DONE_MEANS => ("완료 조건", "Done means", "完成标准"),
        HM_NO_COMMENTS => ("아직 댓글이 없습니다.", "No comments yet.", "还没有评论"),
        HM_TYPE_ANSWER => ("직접 답하기", "Type your answer", "输入你的回答"),
        HM_RECOMMENDED => ("추천", "Recommended", "推荐"),
        HM_COMMENT => ("댓글", "Comment", "评论"),
        HM_DONE_NOTE => ("완료:", "Done:", "已完成："),
        HM_CANCELED_NOTE => ("취소:", "Canceled:", "已取消："),
        HM_SHOW_MORE_TEXT => ("더 보기", "Show more", "展开"),
        HM_SHOW_LESS => ("접기", "Show less", "收起"),
        HM_YOU => ("나", "You", "你"),
        HM_ACT_MADE => ("이 항목을 추가함", "added this item", "添加了此事项"),
        HM_ACT_EDITED => ("내용을 수정함", "edited this", "编辑了此事项"),
        HM_ACT_LINKED => ("링크를 연결함", "linked", "建立了关联"),
        HM_ACT_CLOSED => ("완료로 표시함", "marked this done", "将此事项标记为已完成"),
        HM_ACT_CANCELED => ("취소함", "canceled this", "取消了此事项"),
        HM_ACT_MOVED => ("상태를 바꿈:", "moved this to", "将此事项移至"),
        HM_ACT_SNOOZED => ("{when}까지 미룸", "snoozed this until {when}", "将此事项暂缓至 {when}"),
        HM_ACT_SNOOZED_BARE => ("미룸", "snoozed this", "暂缓了此事项"),
        HM_ACT_UNSNOOZED => ("미루기를 해제함", "unsnoozed this", "取消了此事项的暂缓"),
        HM_AUTOMATIONS => ("자동화", "Automations", "自动化"),
        HM_TIDY_MEMORY => ("메모리 정리", "Tidy memory", "整理记忆"),
        HM_SUGGESTIONS => ("제안", "Suggestions", "建议"),
        HM_PAUSED => ("일시정지됨", "Paused", "已暂停"),
        HM_AUTOMATIONS_EMPTY => ("{name}에게 채팅으로 일정에 맞춰, 또는 어떤 일이 생겼을 때 실행할 일을 부탁하세요.", "Ask {name} in chat to run something on a schedule or when something happens.", "在聊天中让 {name} 按计划运行任务，或在某件事发生时运行。"),
        STATUS_PLANNED => ("예정", "Planned", "已计划"),
        STATUS_WORKING => ("진행 중", "Working", "工作中"),
        STATUS_WAITING => ("대기 중", "Waiting", "等待中"),
        STATUS_NEEDS_YOU => ("확인 필요", "Needs You", "需要你"),
        STATUS_DONE => ("완료", "Done", "完成"),
        STATUS_CANCELED => ("취소됨", "Canceled", "已取消"),
        ACT_MARK_DONE => ("완료", "Done", "完成"),
        ACT_MARK_WORKING => ("진행 중", "Working", "工作中"),
        ACT_MARK_NEEDS_YOU => ("확인 필요", "Needs You", "需要你"),
        ACT_CANCEL_ITEM => ("취소", "Cancel", "取消"),
        ACT_SNOOZE_1H => ("1시간 미루기", "Snooze 1h", "暂缓 1 小时"),
        ACT_SNOOZE_24H => ("24시간 미루기", "Snooze 24h", "暂缓 24 小时"),
        ACT_UNSNOOZE => ("미루기 해제", "Unsnooze", "取消暂缓"),
        SNOOZED_BADGE => ("미룸", "Snoozed", "已暂缓"),
        DONE_MEANS_LABEL => ("완료 기준: {text}", "Done means: {text}", "完成标准：{text}"),
        COMMENT_PLACEHOLDER => ("댓글 남기기…", "Add a comment…", "添加评论..."),
        ADD_COMMENT_BTN => ("댓글 추가", "Comment", "评论"),
        COMMENTS_COUNT => ("활동 {n}건", "Activity: {n}", "活动：{n}"),
        LINKS_LABEL => ("링크", "Links", "链接"),
        LINK_PR => ("PR", "PR", "PR"),
        LINK_DISPATCH => ("디스패치", "Dispatch", "调度"),
        LINK_URL => ("URL", "URL", "URL"),
        LINK_FILE => ("파일", "File", "文件"),
        ADD_LINK_BTN => ("링크 추가", "Add Link", "添加链接"),
        LINK_TARGET_PLACEHOLDER => ("링크 대상 (URL, PR 번호, 파일 경로)…", "Link target (URL, PR ref, file path)…", "链接目标（URL、PR 引用、文件路径）…"),
        SOUL_SECTION => ("SOUL.md", "SOUL.md", "SOUL.md"),
        SOUL_DESC => ("봇의 정체성, 작업 방식, 금지 규칙을 정의합니다.", "Defines who this bot is, how it works, and what it must never do.", "定义此机器人的身份、工作方式，以及绝不能做的事。"),
        SOUL_PLACEHOLDER => ("SOUL.md 내용을 입력하세요…", "Write SOUL.md instructions…", "编写 SOUL.md 指令…"),
        SAVE_SOUL_BTN => ("SOUL.md 저장", "Save SOUL.md", "保存 SOUL.md"),
        SOUL_SAVED => ("SOUL.md를 저장했습니다.", "Saved SOUL.md.", "已保存 SOUL.md。"),
        MEMORY_SECTION => ("MEMORY.md", "MEMORY.md", "MEMORY.md"),
        MEMORY_DESC => ("한 줄에 하나의 사실만 기록합니다. 기존 사실을 삭제하려면 아래 사실 목록에서 '잊기'를 사용하세요.", "One fact per line. To remove an existing fact, use Forget in the fact list below.", "每行一条事实。要移除已有事实，请使用下方事实列表中的“忘记”。"),
        MEMORY_PLACEHOLDER => ("MEMORY.md 내용…", "MEMORY.md content…", "MEMORY.md 内容…"),
        SAVE_MEMORY_BTN => ("MEMORY.md 저장", "Save MEMORY.md", "保存 MEMORY.md"),
        MEMORY_SAVED => ("MEMORY.md를 저장했습니다.", "Saved MEMORY.md.", "已保存 MEMORY.md。"),
        MEMORY_LINE_COUNT => ("{lines} / {cap}줄", "{lines} / {cap} lines", "{lines} / {cap} 行"),
        MEMORY_DELETION_VIOLATION => ("기존 메모리 사실 {n}개가 삭제되어 저장이 차단되었습니다. 의도한 삭제라면 아래 목록에서 '잊기'를 누르세요: {facts}", "Blocked silent deletion of {n} existing fact(s) from MEMORY.md. Use Forget below to remove facts explicitly: {facts}", "已阻止从 MEMORY.md 静默删除 {n} 条已有事实。请使用下方的“忘记”明确移除事实：{facts}"),
        MEMORY_RESTORED_NOTICE => ("삭제된 사실 {n}개가 보호 규칙으로 복원되었습니다.", "Restored {n} protected fact(s) in MEMORY.md.", "已在 MEMORY.md 中恢复 {n} 条受保护的事实。"),
        MEMORY_FACTS_HEADING => ("기록된 메모리 사실 ({n})", "Parsed memory facts ({n})", "解析出的记忆事实（{n}）"),
        MEMORY_FACTS_EMPTY => ("아직 기록된 사실이 없습니다.", "No memory facts recorded yet.", "尚未记录任何记忆事实。"),
        FORGET_BTN => ("잊기", "Forget", "忘记"),
        FORGET_CONFIRM => ("정말 잊기", "Confirm forget", "确认忘记"),
        FORGET_DONE => ("메모리에서 사실을 삭제했습니다.", "Removed fact from memory.", "已从记忆中移除事实。"),
        TIDY_SECTION => ("메모리 관리", "Memory upkeep", "记忆维护"),
        TIDY_DESC => ("중복 사실을 정리하고 줄 수 상한 이내로 정돈합니다.", "Deduplicates facts and compacts MEMORY.md within the line cap.", "去除重复事实，并在行数上限内压缩 MEMORY.md。"),
        RUN_TIDY_BTN => ("메모리 정리 실행", "Run Memory Tidy-up", "运行记忆整理"),
        TIDY_RUNNING => ("정리 중…", "Tidying…", "正在整理…"),
        TIDY_RESULT => ("메모리 정리 완료 (변경 {changes}건): {summary}", "Memory tidy-up complete ({changes} change(s)): {summary}", "记忆整理完成（{changes} 项更改）：{summary}"),
        LOOK_AROUND_SECTION => ("둘러보기", "Look around", "巡视"),
        LOOK_AROUND_DESC => ("최근 항목과 작업 공간을 살펴 다음으로 챙길 제안을 찾습니다.", "Scans recent items and workspace state for proactive next-step suggestions.", "扫描近期事项和工作区状态，主动提出下一步建议。"),
        RUN_LOOK_AROUND_BTN => ("둘러보기 실행", "Run Look Around", "运行巡视"),
        LOOK_AROUND_RUNNING => ("둘러보는 중…", "Scanning…", "扫描..."),
        SUGGESTIONS_HEADING => ("제안 ({n})", "Suggestions ({n})", "建议（{n}）"),
        SUGGESTIONS_EMPTY => ("아직 생성된 제안이 없습니다. '둘러보기 실행'을 눌러 확인하세요.", "No suggestions yet. Click Run Look Around to scan for next steps.", "还没有建议。点击“运行巡视”来查找下一步行动。"),
        SUGGESTION_WHY => ("이유: {text}", "Why: {text}", "原因：{text}"),
        SUGGESTION_ASK => ("제안: {text}", "Ask: {text}", "提问：{text}"),
        SUGGESTION_TRACK_BTN => ("항목으로 추가", "Track as Item", "添加为事项"),
        CONNECTORS_HEADING => ("외부 커넥터 및 접근 제어", "External Connectors & Access", "外部连接器与访问权限"),
        RELOAD_CONNECTORS_BTN => ("커넥터 다시 불러오기", "Reload Connectors", "重新加载连接器"),
        SYNC_NOW_BTN => ("지금 동기화", "Sync Now", "立即同步"),
        CONNECTOR_RELOADED => ("커넥터를 다시 불러왔습니다.", "Reloaded connectors.", "已重新加载连接器。"),
        SYNC_TRIGGERED => ("동기화를 실행했습니다.", "Sync triggered.", "已触发同步。"),
        HEALTH_DISABLED => ("비활성", "Disabled", "已禁用"),
        HEALTH_DISCONNECTED => ("연결 끊김", "Disconnected", "已断开连接"),
        HEALTH_CONNECTING => ("연결 중", "Connecting", "连接中"),
        HEALTH_CONNECTED => ("연결됨", "Connected", "已连接"),
        HEALTH_ERROR => ("오류", "Error", "错误"),
        ENABLE_LABEL => ("활성화", "Enabled", "启用"),
        SAVE_CONNECTOR_BTN => ("커넥터 설정 저장", "Save Connector Settings", "保存连接器设置"),
        CONNECTOR_SAVED => ("커넥터 설정을 저장했습니다.", "Saved connector settings.", "已保存连接器设置。"),
        SECRET_PLACEHOLDER => (
            platform_text!("새 비밀값 입력 (키체인 저장)…", "새 비밀값 입력 (안전 저장소에 보관)…"),
            platform_text!("Enter new secret (stored in Keychain)…", "Enter new secret (stored in credential vault)…"),
            platform_text!("输入新密钥（保存在钥匙串中）…", "输入新密钥（保存在凭据保管库中）…"),
        ),
        SAVE_SECRET_BTN => ("시크릿 저장", "Save Secret", "保存密钥"),
        CLEAR_SECRET_BTN => ("시크릿 삭제", "Clear Secret", "清除密钥"),
        SECRET_SAVED => ("시크릿을 안전하게 저장했습니다.", "Secret saved securely.", "密钥已安全保存。"),
        SECRET_DELETED => ("시크릿을 삭제했습니다.", "Secret removed.", "已移除密钥。"),
        SECRET_CONFIGURED => ("설정됨", "Configured", "已配置"),
        SECRET_NOT_SET => ("미설정", "Not set", "未设置"),
        ACTS_FOR_LABEL => ("권한 대상", "Acts for", "代行身份"),
        ACTS_FOR_OWNER => ("소유자만", "Owner", "所有者"),
        ACTS_FOR_ANYONE => ("누구나", "Anyone", "任何人"),
        ACTS_FOR_MEMBER => ("특정 멤버", "Member", "成员"),
        ACTS_FOR_MEMBER_PLACEHOLDER => ("멤버 ID…", "Member ID…", "成员 ID…"),
        ALLOWED_USERS_LABEL => ("허용 사용자 ID (쉼표 구분)", "Allowed user IDs (comma-separated)", "允许的用户 ID（以逗号分隔）"),
        ALLOWED_CHANNELS_LABEL => ("허용 채널 ID (쉼표 구분)", "Allowed channel IDs (comma-separated)", "允许的频道 ID（以逗号分隔）"),
        ALLOWED_CHATS_LABEL => ("허용 채팅 ID (쉼표 구분 숫자)", "Allowed chat IDs (comma-separated integers)", "允许的聊天 ID（以逗号分隔的整数）"),
        ALLOWED_GUILDS_LABEL => ("허용 서버 ID (쉼표 구분)", "Allowed guild IDs (comma-separated)", "允许的服务器 ID（以逗号分隔）"),
        POLL_INTERVAL_LABEL => ("폴링 주기 (초)", "Poll interval (seconds)", "轮询间隔（秒）"),
        CONN_TELEGRAM => ("Telegram", "Telegram", "Telegram"),
        CONN_TELEGRAM_DESC => ("Telegram Bot API 롱폴링으로 직접 연결합니다.", "Connects directly via Telegram Bot API long-polling.", "通过 Telegram Bot API 长轮询直接连接。"),
        TELEGRAM_TOKEN_LABEL => ("봇 토큰", "Bot token", "机器人令牌"),
        TELEGRAM_CHATS_PLACEHOLDER => ("예: 123456789, -100987654", "e.g. 123456789, -100987654", "例如：123456789, -100987654"),
        TELEGRAM_USERS_PLACEHOLDER => ("예: 123456789", "e.g. 123456789", "例如：123456789"),
        CONN_SLACK => ("Slack Socket Mode", "Slack Socket Mode", "Slack Socket Mode"),
        CONN_SLACK_DESC => ("클라우드 서버 없이 로컬 Slack Socket Mode로 직접 연결합니다.", "Connects locally via Slack Socket Mode with zero cloud server.", "通过 Slack Socket Mode 在本地连接，无需云服务器。"),
        SLACK_APP_TOKEN_LABEL => ("App-Level 토큰 (xapp-…)", "App-Level token (xapp-…)", "应用级令牌（xapp-…）"),
        SLACK_BOT_TOKEN_LABEL => ("Bot 토큰 (xoxb-…)", "Bot token (xoxb-…)", "机器人令牌（xoxb-…）"),
        SLACK_MIRROR_LABEL => ("데스크톱 대화 미러링", "Mirror desktop chats", "镜像桌面端聊天"),
        SLACK_COPY_MANIFEST_BTN => ("Slack App Manifest YAML 복사", "Copy Slack App Manifest YAML", "复制 Slack App Manifest YAML"),
        SLACK_MANIFEST_COPIED => ("Slack App Manifest YAML을 클립보드에 복사했습니다.", "Copied Slack App Manifest YAML to clipboard.", "已将 Slack App Manifest YAML 复制到剪贴板。"),
        CONN_DISCORD => ("Discord Gateway", "Discord Gateway", "Discord Gateway"),
        CONN_DISCORD_DESC => ("Discord Gateway WebSocket으로 직접 연결합니다.", "Connects directly via Discord Gateway WebSocket.", "通过 Discord Gateway WebSocket 直接连接。"),
        DISCORD_TOKEN_LABEL => ("Discord 봇 토큰", "Discord bot token", "Discord 机器人令牌"),
        DISCORD_GUILDS_PLACEHOLDER => ("예: 123456789012345678", "e.g. 123456789012345678", "例如：123456789012345678"),
        CONN_GOOGLE => ("Google Workspace (BYO OAuth)", "Google Workspace (BYO OAuth)", "Google Workspace（自带 OAuth）"),
        CONN_GOOGLE_DESC => ("사용자 자체 Desktop OAuth 클라이언트로 로컬 60초 폴링을 실행합니다.", "Runs 100% locally with your own Desktop OAuth JSON and 60s polling.", "使用你自己的桌面端 OAuth JSON，以 60 秒轮询，100% 在本地运行。"),
        GOOGLE_OAUTH_JSON_LABEL => ("OAuth 클라이언트 JSON", "OAuth client JSON", "OAuth 客户端 JSON"),
        GOOGLE_START_OAUTH_BTN => ("Google OAuth 시작", "Start Google OAuth", "开始 Google OAuth"),
        GOOGLE_OAUTH_OPENED => ("브라우저에서 Google OAuth 인증을 열었습니다.", "Opened Google OAuth consent in your browser.", "已在浏览器中打开 Google OAuth 授权页面。"),
        COMPOSIO_OAUTH_OPENED => ("브라우저에서 Composio 인증을 열었습니다.", "Opened Composio authorization in your browser.", "已在浏览器中打开 Composio 授权。"),
        SESSION_NUMBER => ("세션 #{id}", "Session #{id}", "会话 #{id}"),
        SHORT_AGE_NOW => ("방금", "now", "刚刚"),
        SHORT_AGE_MIN => ("{n}분", "{n}m", "{n} 分钟"),
        SHORT_AGE_HOUR => ("{n}시간", "{n}h", "{n} 小时"),
        SHORT_AGE_DAY => ("{n}일", "{n}d", "{n} 天"),
        GRP_ELAPSED_SEC => ("{s}초", "{s}s", "{s} 秒"),
        GRP_ELAPSED_MIN_SEC => ("{m}분 {s}초", "{m}m {s}s", "{m} 分 {s} 秒"),
        GRP_QUESTION_OPEN_HINT => ("에이전트가 자유 답변을 기다리고 있습니다. 채팅을 열어 답장하세요.", "Waiting for a reply. Open the chat to answer.", "正在等待回复。请打开聊天进行回答。"),
        GRP_TARGETS_PAUSED_HINT => ("대상 봇이 일시정지 상태여서 응답하지 않았습니다.", "Target bots are paused, so nobody replied.", "目标机器人已暂停，因此无人回复。"),
        GOOGLE_SERVICES_LABEL => ("활성화할 Google 서비스", "Google services", "Google 服务"),
        GOOGLE_SVC_GMAIL => ("Gmail", "Gmail", "Gmail"),
        GOOGLE_SVC_CALENDAR => ("Calendar", "Calendar", "日历"),
        GOOGLE_SVC_DRIVE => ("Drive", "Drive", "云端硬盘"),
        GOOGLE_SVC_DOCS => ("Docs", "Docs", "文档"),
        GOOGLE_SVC_SHEETS => ("Sheets", "Sheets", "Google 表格"),
        GOOGLE_SVC_CONTACTS => ("Contacts", "Contacts", "Google 联系人"),
        CONN_GITHUB => ("GitHub", "GitHub", "GitHub"),
        CONN_GITHUB_DESC => ("PR·이슈·CI 상태를 로컬에서 주기적으로 동기화합니다.", "Polls pull requests, issues, and CI status locally.", "在本地轮询拉取请求、议题和 CI 状态。"),
        GITHUB_TOKEN_LABEL => ("GitHub 토큰", "GitHub token", "GitHub 令牌"),
        GITHUB_USE_GH_CLI_LABEL => ("gh CLI 인증 사용", "Use gh CLI authentication", "使用 gh CLI 身份验证"),
        GITHUB_REPOS_LABEL => ("대상 저장소 (owner/repo, 쉼표 구분)", "Repositories (owner/repo, comma-separated)", "仓库（owner/repo，以逗号分隔）"),
        GITHUB_REPOS_PLACEHOLDER => ("예: acme/app, acme/infra", "e.g. acme/app, acme/infra", "例如：acme/app, acme/infra"),
        CONN_LINEAR => ("Linear", "Linear", "Linear"),
        CONN_LINEAR_DESC => ("Linear GraphQL API로 담당·멘션 이슈를 동기화합니다.", "Polls assigned and mentioned issues via Linear GraphQL API.", "通过 Linear GraphQL API 轮询分配给你和提及你的议题。"),
        LINEAR_API_KEY_LABEL => ("Linear API 키", "Linear API key", "Linear API 密钥"),
        LINEAR_TEAMS_LABEL => ("팀 키 (쉼표 구분)", "Team keys (comma-separated)", "团队键（以逗号分隔）"),
        LINEAR_TEAMS_PLACEHOLDER => ("예: ENG, OPS", "e.g. ENG, OPS", "例如：ENG, OPS"),
        CONN_COMPOSIO => ("Composio (BYO)", "Composio (BYO)", "Composio（自带）"),
        CONN_COMPOSIO_DESC => ("사용자 Composio API 키로 24개 큐레이션 앱을 로컬 릴레이에 연결합니다.", "Connects 24 curated apps locally using your own Composio API key.", "使用你自己的 Composio API 密钥，在本地连接 24 个精选应用。"),
        COMPOSIO_API_KEY_LABEL => ("Composio API 키", "Composio API key", "Composio API 密钥"),
        COMPOSIO_APPS_LABEL => ("큐레이션 앱 ({selected}/{total})", "Curated apps ({selected}/{total})", "精选应用（{selected}/{total}）"),
        ACCESS_REQUESTS_HEADING => ("대기 중인 접근 요청 ({n})", "Pending Access Requests ({n})", "待处理的访问请求（{n}）"),
        ACCESS_REQUESTS_EMPTY => ("승인 대기 중인 외부 접근 요청이 없습니다.", "No pending external access requests.", "没有待处理的外部访问请求。"),
        ACCESS_APPROVE_BTN => ("승인", "Approve", "批准"),
        ACCESS_DECLINE_BTN => ("거절", "Decline", "拒绝"),
        ACCESS_PENDING => ("대기 중", "Pending", "等待中"),
        ACCESS_APPROVED => ("승인됨", "Approved", "已批准"),
        ACCESS_DECLINED => ("거절됨", "Declined", "已拒绝"),
        TOOL_RELAY_HEADING => ("BotToolRelay 로컬 릴레이 상태", "BotToolRelay Loopback Status", "BotToolRelay 回环状态"),
        TOOL_RELAY_DESC => ("자격증명은 루프백 릴레이가 주입하며 에이전트 프로세스에는 원시 시크릿을 노출하지 않습니다.", "Injects credentials locally on loopback so raw secrets never reach the agent.", "在本地回环地址注入凭据，使原始密钥永远不会传到智能体。"),
        TOOL_RELAY_RUNNING => ("실행 중", "Running", "运行中"),
        TOOL_RELAY_STOPPED => ("유휴 (지연 시작)", "Idle (lazy)", "空闲（按需启动）"),
        TOOL_RELAY_TOOLS_COUNT => ("연결된 MCP 서버 {n}개", "{n} connected MCP server(s)", "{n} 个已连接的 MCP 服务器"),
        TOOL_RELAY_REFRESH_BTN => ("상태 확인", "Check Status", "检查状态"),
        CURATED_MCP_HEADING => ("큐레이션 MCP 앱 ({enabled}/{total})", "Curated MCP Apps ({enabled}/{total})", "精选 MCP 应用（{enabled}/{total}）"),
        CURATED_MCP_DESC => ("13개 공식 MCP 서버를 원클릭으로 켜고 인증 정보를 연결하세요.", "Toggle any of the 13 curated MCP servers and configure credentials.", "开启或关闭 13 个精选 MCP 服务器，并配置凭据。"),
        MCP_AUTH_OAUTH => ("OAuth", "OAuth", "OAuth"),
        MCP_AUTH_BEARER => ("토큰 헤더", "Bearer Header", "Bearer 请求头"),
        MCP_AUTH_NONE => ("공개", "Public", "公开"),
        MCP_DOCS_BTN => ("문서", "Docs", "文档"),
        MCP_SECRET_PLACEHOLDER => ("인증 토큰 / API 키 입력…", "Enter auth token / API key…", "输入认证令牌 / API 密钥…"),
        CUSTOM_MCP_HEADING => ("커스텀 MCP 엔드포인트", "Custom MCP Endpoints", "自定义 MCP 端点"),
        CUSTOM_MCP_NAME_PLACEHOLDER => ("서버 이름 (예: Internal Docs)", "Server name (e.g. Internal Docs)", "服务器名称（例如 Internal Docs）"),
        CUSTOM_MCP_URL_PLACEHOLDER => ("엔드포인트 URL (https://…)", "Endpoint URL (https://…)", "端点 URL（https://…）"),
        CUSTOM_MCP_HEADER_PLACEHOLDER => ("인증 헤더명 (선택, 예: Authorization)", "Auth header name (optional, e.g. Authorization)", "认证标头名称（可选，例如 Authorization）"),
        CUSTOM_MCP_ADD_BTN => ("엔드포인트 추가", "Add Endpoint", "添加端点"),
        CUSTOM_MCP_REMOVE_BTN => ("제거", "Remove", "移除"),
        CUSTOM_MCP_EMPTY => ("추가된 커스텀 MCP 엔드포인트가 없습니다.", "No custom MCP endpoints configured.", "尚未配置自定义 MCP 端点。"),
        SHARING_HEADING => ("공유 및 마이그레이션", "Sharing & Migration", "共享与迁移"),
        SHARING_DESC => ("시크릿이 제거된 .zip 패키지로 봇을 공유하거나 다른 도구에서 가져옵니다.", "Export sanitized .zip packages (without secrets) or import bots from other apps.", "导出已脱敏的 .zip 包（不含密钥），或从其他应用导入机器人。"),
        EXPORT_INCLUDE_MEMORY => ("내보내기에 MEMORY.md 포함", "Include MEMORY.md in export", "导出时包含 MEMORY.md"),
        EXPORT_BOT_BTN => ("봇 내보내기 (.zip)", "Export Bot (.zip)", "导出机器人（.zip）"),
        EXPORT_SUCCESS => ("봇 패키지를 저장했습니다: {path}", "Exported bot package to: {path}", "已将机器人包导出至：{path}"),
        IMPORT_TITLE => ("봇 가져오기", "Import Bots", "导入机器人"),
        IMPORT_DESC => (".zip 봇 패키지를 가져오거나 Orca, OpenClaw, Hermes, OpenBot에 저장된 로컬 봇을 검색해 마이그레이션하세요.", "Import a .zip bot package or scan local bots from Orca, OpenClaw, Hermes, and OpenBot.", "导入 .zip 机器人包，或扫描来自 Orca、OpenClaw、Hermes 和 OpenBot 的本地机器人。"),
        IMPORT_ZIP_BTN => (".zip 파일 선택해 가져오기", "Import from .zip file", "从 .zip 文件导入"),
        IMPORT_ZIP_TOO_LARGE => (".zip 파일이 최대 크기({max} KiB)를 초과합니다.", "Zip archive exceeds the {max} KiB limit.", "Zip 压缩包超过 {max} KiB 上限。"),
        IMPORT_EXTERNAL_TITLE => ("외부 앱에서 가져오기", "Import from External Apps", "从外部应用导入"),
        IMPORT_SOURCE_ALL => ("전체 앱", "All apps", "所有应用"),
        IMPORT_SOURCE_ORCA => ("Orca", "Orca", "Orca"),
        IMPORT_SOURCE_OPENCLAW => ("OpenClaw", "OpenClaw", "OpenClaw"),
        IMPORT_SOURCE_HERMES => ("Hermes", "Hermes", "Hermes"),
        IMPORT_SOURCE_OPENBOT => ("OpenBot", "OpenBot", "OpenBot"),
        SCAN_EXTERNAL_BTN => ("로컬 봇 스캔", "Scan Local Bots", "扫描本地机器人"),
        IMPORT_ALL_BTN => ("발견된 봇 가져오기", "Import Discovered Bots", "导入已发现的机器人"),
        IMPORT_EMPTY => ("아직 발견된 외부 봇이 없습니다. '로컬 봇 스캔'을 눌러 확인하세요.", "No external bots found yet. Click Scan Local Bots to search.", "尚未发现外部机器人。点击“扫描本地机器人”进行查找。"),
        IMPORT_SCAN_FOUND => ("외부 봇 {n}개를 찾았습니다.", "Found {n} external bot(s).", "找到 {n} 个外部机器人。"),
        IMPORT_SUCCESS => ("봇 {n}개를 가져왔습니다.", "Imported {n} bot(s).", "已导入 {n} 个机器人。"),
        RUNTIME_CLAUDE => ("Claude Code", "Claude Code", "Claude Code"),
        RUNTIME_CODEX => ("Codex", "Codex", "Codex"),
        RUNTIME_AGY => ("Antigravity", "Antigravity", "Antigravity"),
        RUNTIME_OPENCODE => ("OpenCode", "OpenCode", "OpenCode"),
        RUNTIME_CURSOR => ("Cursor", "Cursor", "Cursor"),
        RUNTIME_PI => ("Pi", "Pi", "Pi"),
        RUNTIME_GROK => ("Grok", "Grok", "Grok"),
        RUNTIME_OMP => ("OMP", "OMP", "OMP"),
        OPEN_URL_BTN => ("열기", "Open", "打开"),
        GROUP_CHATS_HEADING => ("그룹 채팅", "Group Chats", "群组聊天"),
        NEW_GROUP_BTN => ("+ 새 그룹", "+ New Group", "+ 新建群组"),
        NO_GROUPS_EMPTY => ("아직 그룹 채팅이 없습니다.", "No group chats yet.", "还没有群组聊天。"),
        TAB_SETTINGS => ("설정", "Settings", "设置"),
        OPEN_CHAT_PAUSED_TOOLTIP => ("봇이 일시정지되어 있습니다. 먼저 재개하세요.", "Bot is paused. Resume it first to open a chat.", "机器人已暂停。请先恢复它，再打开聊天。"),
        CHATS_HEADING => ("활성 채팅 세션 ({n})", "Chat Sessions ({n})", "聊天会话（{n}）"),
        CHATS_EMPTY => ("진행 중인 채팅 세션이 없습니다. '채팅 열기'로 시작하세요.", "No chat sessions yet. Click Open Chat to start.", "还没有聊天会话。点击“打开聊天”开始。"),
        CHAT_SESSION_LIVE => ("실행 중", "Live", "进行中"),
        CHAT_SESSION_READY => ("준비됨", "Ready", "就绪"),
        CHAT_SESSION_STOPPED => ("종료됨", "Stopped", "已停止"),
        CHAT_SESSION_WORKING => ("진행 중", "Working", "工作中"),
        CHAT_STAGED_BADGE => ("다음 턴: {target}", "Next turn: {target}", "下一轮：{target}"),
        CHAT_FOCUS_BTN => ("열기", "Focus", "聚焦"),
        CHAT_RESET_BTN => ("새 스레드", "Reset Chat", "重置聊天"),
        CHAT_STOP_BTN => ("중지", "Stop", "停止"),
        CHAT_RESTART_BTN => ("세션 재시작", "Restart session", "重启会话"),
        CHAT_APPLY_RESTART_BTN => ("세션 재시작하여 적용", "Apply & restart session", "应用并重启会话"),
        CHAT_SESSION_RESTARTED => ("변경한 모델·추론 설정으로 세션을 재시작했습니다.", "Session restarted with updated model/effort.", "已使用更新后的模型/推理强度重启会话。"),
        CHAT_RETRY_KICKOFF_BTN => ("첫 인사 재시도", "Retry Kickoff", "重试开场"),
        CHAT_RUN_AGAIN_BTN => ("다시 실행", "Run Again", "再次运行"),
        CHAT_TAKEOVER_BTN => ("작업공간 인수", "Take Over", "接管"),
        CHAT_TOGGLE_BTN => ("채팅 ({n})", "Chats ({n})", "聊天（{n}）"),
        DIRTY_UNSAVED_BADGE => ("미저장 변경", "Unsaved changes", "未保存的更改"),
        DIRTY_LEAVE_TITLE => ("저장하지 않은 변경이 있습니다", "Unsaved changes", "未保存的更改"),
        DIRTY_LEAVE_DESC => ("SOUL.md 또는 MEMORY.md 수정 내용을 저장하지 않고 다른 봇으로 이동할까요?", "Discard unsaved SOUL.md or MEMORY.md edits and switch bots?", "要放弃未保存的 SOUL.md 或 MEMORY.md 修改并切换机器人吗？"),
        DIRTY_DISCARD_BTN => ("변경 버리고 이동", "Discard & Switch", "放弃并切换"),
        SWITCH_BOT_LABEL => ("봇 전환", "Select bot", "选择机器人"),
        HOST_SWITCH_LABEL => ("대상 호스트: {host}", "Host: {host}", "主机：{host}"),
        HOST_LOCAL => ("내 Mac", "My Mac", "我的 Mac"),
        ERR_INVALID_SLUG => ("슬러그는 소문자·숫자·하이픈·밑줄(최대 48자)만 사용할 수 있습니다.", "Slug must use lowercase letters, numbers, hyphens, or underscores (max 48 chars).", "短标识只能使用小写字母、数字、连字符或下划线（最多 48 个字符）。"),
        FIELD_EFFORT => ("추론 강도", "Reasoning effort", "推理强度"),
        EFFORT_DEFAULT => ("기본", "Default", "默认"),
        EFFORT_LOW => ("낮음", "Low", "低"),
        EFFORT_MEDIUM => ("중간", "Medium", "中"),
        EFFORT_HIGH => ("높음", "High", "高"),
        EFFORT_XHIGH => ("매우 높음", "Extra high", "极高"),
        EFFORT_MAX => ("최대", "Max", "最大"),
        FIELD_PERMISSION => ("권한 모드", "Permission mode", "权限模式"),
        PERMISSION_MANUAL => ("승인 요청", "Ask for approval", "请求批准"),
        PERMISSION_YOLO => ("전체 접근", "Full access", "完全访问"),
        ERR_UNEXPECTED_DAEMON_RESPONSE => ("데몬에서 예상치 못한 응답을 받았습니다.", "Unexpected response from daemon.", "守护进程返回了意外响应。"),
        ERR_INVALID_OAUTH_URL => ("유효하지 않은 OAuth URL입니다.", "Invalid OAuth URL.", "OAuth URL 无效。"),
        ERR_OAUTH_JSON_TOO_LARGE => ("OAuth JSON 파일은 1 MiB 이하만 사용할 수 있습니다.", "OAuth JSON file must be 1 MiB or smaller.", "OAuth JSON 文件必须不超过 1 MiB。"),
        ERR_INVALID_POLL_SECS => ("폴링 간격은 1 이상의 초 단위 정수여야 합니다.", "Poll interval must be a positive number of seconds.", "轮询间隔必须大于 0 秒。"),
        ERR_INVALID_NUMERIC_IDS => ("숫자 ID를 쉼표로 구분해 입력하세요.", "Enter numeric IDs separated by commas.", "请输入以逗号分隔的数字 ID。"),
        ERR_WAIT_REASON_INVALID => ("대기 사유는 한 줄, 최대 {max}자까지 입력할 수 있습니다.", "Waiting reason must be a single line up to {max} characters.", "等待原因必须为单行，最多 {max} 个字符。"),
        TOPIC_LOADING => ("주제를 불러오는 중…", "Loading topic…", "正在加载主题…"),
        TOPIC_LOAD_FAILED => ("주제를 불러오지 못했습니다.", "Failed to load topic.", "加载主题失败。"),
        GRP_SINGLE_NAME_REQUIRED => ("봇 1개 그룹은 이름을 입력해야 합니다.", "Enter a name for a 1-bot group.", "请为只含 1 个机器人的群组输入名称。"),
        OAUTH_STATUS_CONNECTED => ("연결됨", "Connected", "已连接"),
        OAUTH_STATUS_PENDING => ("인증 대기 중", "Pending", "等待中"),
        OAUTH_STATUS_EXPIRED => ("만료됨", "Expired", "已过期"),
        OAUTH_STATUS_ERROR => ("오류", "Error", "错误"),
        OAUTH_STATUS_DISCONNECTED => ("연결 안 됨", "Not connected", "未连接"),
        ACCESS_REQUESTS_PENDING_BANNER => ("대기 중인 접근 요청 {n}건", "Pending access requests: {n}", "待处理的访问请求：{n}"),
        SETTINGS_IDENTITY_HEADING => ("정체성 · 아바타", "Identity & Avatar", "身份与头像"),
        SETTINGS_RUNTIME_HEADING => ("런타임 · 모델 · 작업공간", "Runtime, Model & Workspace", "运行时、模型与工作区"),
        SETTINGS_AVATAR_LABEL => ("아바타 이미지", "Avatar image", "头像图片"),
        SETTINGS_UPLOAD_AVATAR_BTN => ("사진 업로드", "Upload picture", "上传图片"),
        SETTINGS_CLEAR_AVATAR_BTN => ("아바타 제거", "Clear Avatar", "清除头像"),
        SETTINGS_AVATAR_COLOR_LABEL => ("배지 색상", "Accent color", "强调色"),
        SETTINGS_NOTIFICATIONS_HEADING => ("알림 설정", "Notifications", "通知"),
        NOTIFY_NEEDS_PERMISSION => ("승인 요청 시 알림", "Notify when permission is needed", "需要权限时通知"),
        NOTIFY_TASK_COMPLETE => ("작업 완료 시 알림", "Notify on task completion", "任务完成时通知"),
        NOTIFY_COULD_NOT_FINISH => ("실패·중단 시 알림", "Notify when a run could not finish", "运行未能完成时通知"),
        SETTINGS_SCHEDULES_HEADING => ("반복 크론 스케줄 ({n})", "Recurring Schedules ({n})", "周期计划（{n}）"),
        SCHEDULE_NAME_PLACEHOLDER => ("스케줄 이름 (예: 아침 브리핑)", "Schedule name (e.g. Morning Digest)", "计划名称（例如晨间摘要）"),
        SCHEDULE_CRON_PLACEHOLDER => ("크론 표현식 (예: 0 9 * * 1-5)", "Cron expression (e.g. 0 9 * * 1-5)", "Cron 表达式（例如 0 9 * * 1-5）"),
        SCHEDULE_PROMPT_PLACEHOLDER => ("실행할 프롬프트…", "Prompt to run on schedule…", "按计划运行的提示词…"),
        SCHEDULE_ADD_BTN => ("스케줄 추가", "Add Schedule", "添加计划"),
        SCHEDULE_EMPTY => ("등록된 스케줄이 없습니다.", "No schedules configured yet.", "尚未配置任何计划。"),
        SETTINGS_SAVE_BTN => ("설정 저장", "Save Settings", "保存设置"),
        SETTINGS_AVATAR_TOO_LARGE => ("PNG 파일은 512 KiB 이하만 업로드할 수 있습니다.", "PNG avatar must be 512 KiB or smaller.", "PNG 头像必须不超过 512 KiB。"),
        SETTINGS_AVATAR_INVALID_PNG => ("올바른 PNG 이미지 파일이 아닙니다.", "Selected file is not a valid PNG image.", "所选文件不是有效的 PNG 图片。"),
        ERR_EMPTY_SCHEDULE => ("스케줄 이름·크론·프롬프트를 모두 입력하세요.", "Enter schedule name, cron expression, and prompt.", "请输入计划名称、Cron 表达式和提示词。"),
        GROUP_NAME_PLACEHOLDER => ("그룹 이름 (예: 릴리스 팀)", "Group name (e.g. Release Crew)", "群组名称（例如发布小组）"),
        GROUP_DESC_PLACEHOLDER => ("그룹 설명 (선택)…", "Group description (optional)…", "群组描述（可选）…"),
        GROUP_MEMBERS_LABEL => ("참여 봇 선택", "Select member bots", "选择机器人成员"),
        GROUP_CREATE_BTN => ("그룹 생성", "Create Group", "创建群组"),
        GROUP_UPDATE_BTN => ("그룹 저장", "Save Group", "保存群组"),
        GROUP_DELETE_BTN => ("그룹 삭제", "Delete Group", "删除群组"),
        GROUP_MOVE_UP => ("위로", "Up", "上"),
        GROUP_MOVE_DOWN => ("아래로", "Down", "下"),
        GROUP_THREADS_HEADING => ("스레드", "Threads", "对话"),
        GROUP_NEW_THREAD_PLACEHOLDER => ("새 스레드 제목 (선택)…", "New thread title (optional)…", "新对话标题（可选）…"),
        GROUP_NEW_THREAD_BTN => ("+ 새 스레드", "+ New Thread", "+ 新建对话"),
        GROUP_REPLY_MODE_LABEL => ("응답 대상", "Reply mode", "回复模式"),
        GROUP_MODE_MENTIONS => ("@멘션", "@Mentions", "@提及"),
        GROUP_MODE_ALL => ("모든 봇", "All bots", "所有机器人"),
        GROUP_MODE_SELECTED => ("선택됨", "Selected", "已选择"),
        GROUP_MESSAGE_PLACEHOLDER => ("메시지 입력 (@봇이름으로 멘션, Enter 전송)…", "Send a message (@bot to mention, Enter to send)…", "发送消息（使用 @机器人名 提及，按 Enter 发送）…"),
        GROUP_SEND_BTN => ("보내기", "Send", "发送"),
        GROUP_STOP_BTN => ("실행 중지", "Stop", "停止"),
        GROUP_RUNNING_BADGE => ("봇 응답 중…", "Running…", "正在运行…"),
        GROUP_MESSAGES_EMPTY => ("대화가 아직 없습니다. 아래에서 메시지를 보내세요.", "No messages yet. Start the conversation below.", "还没有消息。在下方开始对话。"),
        ERR_GROUP_MEMBERS => ("최소 1개 이상의 봇 멤버를 선택하세요.", "Select at least one member bot.", "请至少选择一个机器人成员。"),
        MEMORY_HISTORY_HEADING => ("메모리 변경 이력 ({n})", "Memory History ({n})", "记忆历史记录（{n}）"),
        MEMORY_HISTORY_EMPTY => ("기록된 메모리 변경 이력이 없습니다.", "No memory change history yet.", "还没有记忆更改历史。"),
        MEMORY_UNDO_BTN => ("되돌리기", "Undo", "撤销"),
        MEMORY_UNDONE_BADGE => ("되돌려짐", "Undone", "已撤销"),
        FACT_EDIT_BTN => ("수정", "Edit", "编辑"),
        FACT_SAVE_BTN => ("적용", "Apply", "应用"),
        MEMORY_TIDY_AUTO_LABEL => ("자동 메모리 정리", "Automatic tidy-up", "自动整理"),
        MEMORY_TIDY_INTERVAL_LABEL => ("정리 주기", "Tidy interval", "整理间隔"),
        MEMORY_TIDY_UNDO_BTN => ("마지막 정리 되돌리기", "Undo Last Tidy", "撤销上次整理"),
        MEMORY_TIDY_STATUS_FAILS => ("연속 실패 {n}회", "{n} consecutive failure(s)", "连续失败 {n} 次"),
        MEMORY_TOPICS_HEADING => ("주제별 메모리 파일 ({n})", "Memory Topics ({n})", "记忆主题（{n}）"),
        MEMORY_TOPICS_EMPTY => ("주제 파일(memory/<topic>.md)이 아직 없습니다.", "No memory topic files yet.", "还没有记忆主题文件。"),
        MEMORY_TOPIC_NAME_PLACEHOLDER => ("새 주제 이름 (예: preferences)", "New topic slug (e.g. preferences)", "新主题短标识（例如 preferences）"),
        MEMORY_TOPIC_CONTENT_PLACEHOLDER => ("주제 메모리 내용 (markdown)…", "Topic markdown content…", "主题 Markdown 内容…"),
        MEMORY_TOPIC_SAVE_BTN => ("주제 저장", "Save Topic", "保存主题"),
        LOOK_AROUND_ENABLED_LABEL => ("주기적 주변 살펴보기", "Scheduled Look Around", "计划巡视"),
        LOOK_AROUND_WEEKDAYS_LABEL => ("평일만 실행", "Weekdays only", "仅限工作日"),
        LOOK_AROUND_FOCUS_PLACEHOLDER => ("집중해서 살필 영역 (선택)…", "Focus area (optional)…", "巡视重点（可选）…"),
        LOOK_AROUND_SAVE_BTN => ("둘러보기 설정 저장", "Save Look Around", "保存巡视设置"),
        SUGGESTION_START_BTN => ("바로 실행", "Start", "开始"),
        SUGGESTION_DISMISS_BTN => ("무시", "Dismiss", "关闭"),
        DECISION_ANSWER_PLACEHOLDER => ("직접 답변 입력…", "Type custom answer…", "输入自定义回答…"),
        DECISION_SUBMIT_BTN => ("답변 제출", "Submit Answer", "提交回答"),
        DECISION_RECOMMENDED => ("추천", "Recommended", "推荐"),
        ITEM_EDIT_BTN => ("수정", "Edit", "编辑"),
        ITEM_EDIT_TITLE_PLACEHOLDER => ("제목…", "Title…", "标题…"),
        ITEM_EDIT_DESC_PLACEHOLDER => ("설명…", "Description…", "描述…"),
        ITEM_EDIT_DONE_PLACEHOLDER => ("완료 기준…", "Done means…", "完成标准…"),
        ITEM_CLOSE_NOTE_PLACEHOLDER => ("완료/취소 메모 (선택)…", "Close note (optional)…", "完成或取消备注（可选）…"),
        ITEM_TIMELINE_SHOW_ALL => ("활동 모두 보기 ({n}건)", "Show all activity ({n})", "显示全部活动（{n}）"),
        ITEM_TIMELINE_COLLAPSE => ("최근 4건만 보기", "Collapse timeline", "折叠时间线"),
        ITEM_MARK_READ_BTN => ("확인 완료 표시", "Mark Opened", "标记为已打开"),
        ERR_EMPTY_FIELD => ("내용을 입력하세요.", "Enter a non-empty value.", "请输入非空内容。"),
        TEST_CONNECTOR_BTN => ("연결 테스트", "Test Connection", "测试连接"),
        TEST_CONNECTOR_OK => ("연결 성공: {detail}", "Connected: {detail}", "已连接：{detail}"),
        TEST_CONNECTOR_FAIL => ("연결 실패: {detail}", "Test failed: {detail}", "测试失败：{detail}"),
        LAST_SYNC_LABEL => ("최근 동기화: {ts}", "Last sync: {ts}", "上次同步：{ts}"),
        CONNECTOR_ACCOUNT_LABEL => ("계정: {name}", "Account: {name}", "账户：{name}"),
        ACCESS_SCOPE_BOT => ("현재 봇", "This bot", "此机器人"),
        ACCESS_SCOPE_ALL => ("전체 봇", "All bots", "所有机器人"),
        PAIRING_CODE_PLACEHOLDER => ("페어링 코드 입력…", "Enter pairing code…", "输入配对码…"),
        REDEEM_PAIRING_BTN => ("코드 승인", "Redeem Code", "使用配对码"),
        GOOGLE_PICK_JSON_BTN => ("OAuth JSON 선택", "Choose OAuth JSON", "选择 OAuth JSON"),
        GOOGLE_CONNECTED_BADGE => ("토큰 연결됨", "Token connected", "令牌已连接"),
        DEFAULT_TRACKER_LABEL => ("기본 트래커 봇으로 지정", "Default tracker bot", "默认跟踪机器人"),
        DEFAULT_TRACKER_ACTIVE => ("기본 봇", "Default bot", "默认机器人"),
        COMPOSIO_CONNECT_BTN => ("연결", "Connect", "连接"),
        COMPOSIO_DISCONNECT_BTN => ("해제", "Disconnect", "断开连接"),
        COMPOSIO_CONNECTIONS_HEADING => ("연결된 앱 계정 ({n})", "Connected accounts ({n})", "已连接账户（{n}）"),
        ROLLBACK_NOTICE => ("설정 저장에 실패해 새 시크릿을 되돌렸습니다: {err}", "Rolled back saved secret after config failure: {err}", "配置失败后已回滚已保存的密钥：{err}"),
        MCP_OAUTH_START_BTN => ("브라우저 로그인", "Sign in via Browser", "通过浏览器登录"),
        MCP_OAUTH_CHECK_BTN => ("상태 확인", "Check Auth", "检查授权"),
        MCP_OAUTH_CANCEL_BTN => ("취소", "Cancel Auth", "取消授权"),
        MCP_OAUTH_STATUS => ("OAuth 상태: {status}", "OAuth: {status}", "OAuth：{status}"),
        CUSTOM_MCP_KIND_HTTP => ("HTTP URL", "HTTP URL", "HTTP URL"),
        CUSTOM_MCP_KIND_STDIO => ("Stdio 명령", "Stdio command", "Stdio 命令"),
        CUSTOM_MCP_CMD_PLACEHOLDER => ("실행 명령 (예: npx -y @modelcontextprotocol/server-filesystem .)", "Command (e.g. npx -y @mcp/server …)", "命令（例如 npx -y @mcp/server …）"),
        MCP_TOOL_CONNECTED => ("{n}개 도구", "{n} tool(s)", "{n} 个工具"),
        IMPORT_NAME_OVERRIDE_PLACEHOLDER => ("가져올 봇 이름 덮어쓰기 (선택)", "Name override (optional)", "覆盖名称（可选）"),
        IMPORT_SLUG_OVERRIDE_PLACEHOLDER => ("가져올 슬러그 덮어쓰기 (선택)", "Slug override (optional)", "覆盖短标识（可选）"),
        IMPORT_AGENT_OVERRIDE_PLACEHOLDER => ("런타임 덮어쓰기 (선택, 예: claude)", "Runtime override (optional, e.g. claude)", "覆盖运行时（可选，例如 claude）"),
        IMPORT_PATH_PLACEHOLDER => ("스캔 폴더 지정 (비워 두면 기본 위치)", "Custom scan folder (optional)", "自定义扫描文件夹（可选）"),
        IMPORT_SELECTED_BTN => ("선택한 봇 가져오기 ({n})", "Import Selected ({n})", "导入所选（{n}）") ,
        IMPORT_TOGGLE_ALL => ("전체 선택/해제", "Toggle All", "全选/取消全选"),
        GRP_NEW_TITLE => ("새 그룹", "New group", "新建群组"),
        GRP_MANAGE_MEMBERS => ("멤버 관리", "Manage members", "管理成员"),
        GRP_MANAGE_MEMBERS_MENU => ("멤버 관리…", "Manage members…", "管理成员…"),
        GRP_SHARED_ROOM_DESC => ("그룹 안의 봇들이 한 방을 공유합니다.", "Bots in a group share one room.", "群组中的机器人共用一个聊天室。"),
        GRP_NAME_PLACEHOLDER => ("그룹 이름 입력", "Name your group", "为你的群组命名"),
        GRP_NAME_TWO => ("{a} & {b}", "{a} & {b}", "{a} 和 {b}"),
        GRP_NAME_THREE => ("{a}, {b} & {c}", "{a}, {b} & {c}", "{a}、{b} 和 {c}"),
        GRP_NAME_MANY => ("{a}, {b} 외 {n}명", "{a}, {b} & {n} more", "{a}、{b} 和另外 {n} 个"),
        GRP_USE_SUGGESTED_TIP => ("{name} 사용 (Tab)", "Use {name} (Tab)", "使用 {name}（Tab）"),
        GRP_MEMBERS_LABEL => ("멤버", "Members", "成员"),
        GRP_PICKED_COUNT => ("{n}명 선택됨", "{n} picked", "已选择 {n} 个"),
        GRP_FILTER_PLACEHOLDER => ("봇 검색…", "Filter bots…", "筛选机器人…"),
        GRP_NO_BOTS_FOUND => ("\"{query}\"에 맞는 봇이 없습니다", "No bots match \"{query}\"", "没有与“{query}”匹配的机器人"),
        GRP_PICK_TWO => ("봇을 2명 이상 선택하세요", "Pick 2 or more bots", "请至少选择 2 个机器人"),
        GRP_PICK_ONE => ("봇을 1명 이상 선택하세요", "Pick at least 1 bot", "请至少选择 1 个机器人"),
        GRP_REMOVE_REPLY_WARN => ("{name}을(를) 빼면 기본 응답이 '멘션한 봇만'으로 바뀝니다.", "Removing {name} will switch default replies to Only when mentioned.", "移除 {name} 后，默认回复将切换为“仅在被提及时”。"),
        GRP_DELETE_BTN => ("그룹 삭제", "Delete group", "删除群组"),
        GRP_DELETE_MENU => ("그룹 삭제…", "Delete group…", "删除群组…"),
        GRP_DELETE_TITLE => ("{name} 그룹을 삭제할까요?", "Delete {name}?", "要删除 {name} 吗？"),
        GRP_DELETE_BODY => ("소속 봇들은 삭제되지 않고 그대로 남습니다.", "Its bots are not deleted.", "其中的机器人不会被删除。"),
        GRP_CREATE_BTN => ("만들기", "Create", "创建"),
        GRP_SAVE_BTN => ("저장", "Save", "保存"),
        GRP_NEW_THREAD => ("{name}에서 새 스레드", "New thread in {name}", "在 {name} 中新建对话"),
        GRP_STARTS_FRESH => ("새로 시작", "starts fresh", "全新开始"),
        GRP_REPLY_PICKER_TITLE => ("내 메시지에 답할 대상", "Who answers your messages", "谁回复你的消息"),
        GRP_REPLIES_PREFIX => ("응답", "Replies", "回复"),
        GRP_ALL_BOTS => ("모든 봇", "All bots", "所有机器人"),
        GRP_ONLY_MENTIONED => ("멘션한 봇만", "Only when mentioned", "仅在被提及时"),
        GRP_N_MENTIONED => ("{n}명 멘션됨", "{n} mentioned", "已提及 {n} 个"),
        GRP_ALL_AND_N => ("모든 봇 · {n}명", "All bots · {n}", "所有机器人 · {n}"),
        GRP_DEFAULT_LABEL => ("기본값", "Default", "默认"),
        GRP_EMPTY_HINT => ("이 그룹과 대화를 시작해 보세요. @이름 또는 @everyone으로 봇을 부를 수 있습니다.", "Start a conversation with this group. Mention bots with @Name or @everyone.", "开始与此群组对话。使用 @名称 或 @everyone 提及机器人。"),
        GRP_LOAD_EARLIER => ("이전 메시지 불러오기", "Load earlier messages", "加载更早的消息"),
        GRP_LOADING => ("불러오는 중…", "Loading…", "加载中…"),
        GRP_YOU_SENDER => ("나", "You", "你"),
        GRP_EVERYONE_LABEL => ("모두 (@everyone)", "Everyone", "所有人"),
        GRP_EVERYONE_DESC => ("그룹의 모든 봇 부르기", "Ping every bot in this group", "通知此群组中的所有机器人"),
        GRP_COMPOSER_HINT => ("메시지를 입력하세요 (@이름 또는 @everyone으로 멘션)…", "Message this group (@Name or @everyone to mention)…", "给此群组发送消息（使用 @名称 或 @everyone 提及）…"),
        GRP_MEMBER_REMOVED => ("멤버에서 빠짐", "Member removed", "成员已移除"),
        GRP_QUEUED => ("대기 중", "Queued", "已排队"),
        GRP_DELIVERY_UNCONFIRMED => ("전달 미확인", "Delivery unconfirmed", "投递未确认"),
        GRP_STARTING => ("시작 중…", "Starting…", "正在启动…"),
        GRP_NOT_STARTED => ("시작되지 않음", "Not started", "尚未启动"),
        GRP_TURN_EXPAND => ("활동 펼치기", "Show activity", "显示活动"),
        GRP_TURN_COLLAPSE => ("활동 접기", "Hide activity", "隐藏活动"),
        GRP_TURN_STOP => ("{name} 중지", "Stop {name}", "停止 {name}"),
        GRP_TURN_REPLY => ("{name}에게 답장", "Reply to {name}", "回复 {name}"),
        GRP_NEEDS_YOU_TITLE => ("{name} · 확인 필요", "{name} · Needs you", "{name} · 需要你处理"),
        GRP_PEER_SAID_ONE => ("{from}이(가) {to}에게 요청함", "{from} asked {to}", "{from} 向 {to} 提问"),
        GRP_PEER_SAID_MANY => ("{from}이(가) {n}명에게 요청함", "{from} asked {n} bots", "{from} 向 {n} 个机器人提问"),
        GRP_PANEL_TITLE => ("그룹 항목", "Group items", "群组事项"),
        GRP_PANEL_MEMBERS => ("멤버 {n}", "Members {n}", "成员 {n}"),
        GRP_PANEL_FILTER_BOT => ("봇", "Bot", "机器人"),
        GRP_PANEL_FILTER_ALL_BOTS => ("모든 봇", "All bots", "所有机器人"),
        GRP_PANEL_FILTER_CHAT => ("대화 범위", "Chat", "聊天"),
        GRP_PANEL_SCOPE_THIS_GROUP => ("이 그룹", "This group", "此群组"),
        GRP_PANEL_SCOPE_ALL_WORK => ("소속 봇 전체 작업", "All their work", "成员的全部工作"),
        GRP_PANEL_CLEAR_FILTERS => ("필터 지우기", "Clear filters", "清除筛选"),
        GRP_PANEL_NO_ITEMS => ("이 그룹에서 나온 항목이 아직 없습니다.", "No items from this group yet", "此群组还没有事项"),
        GRP_PANEL_NO_MATCHES => ("필터와 일치하는 항목이 없습니다.", "No items match your filters", "没有符合筛选条件的事项"),
        GRP_PANEL_SHOW_ALL_WORK => ("소속 봇 전체 작업 보기", "Show all their work", "显示成员的全部工作"),
        GRP_THREAD_MAIN => ("기본 방", "Main room", "主聊天室"),
        GRP_THREAD_NEW => ("새 스레드", "New thread", "新对话"),
        GRP_SEND_BTN => ("전송", "Send", "发送"),
        GRP_BACK_ITEMS => ("그룹 항목으로", "Back to Group", "返回群组"),
        GRP_SEND_FAILED => ("메시지를 보내지 못했습니다: {err}", "Could not send message: {err}", "无法发送消息：{err}"),
        GRP_NO_MENTIONED_HINT => ("멘션된 봇이 없어 응답이 실행되지 않았습니다.", "No bots matched that mention.", "该提及未匹配到任何机器人。"),
        // Domain A — Bots sidebar 1:1 parity
        SB_SECTION_TITLE => ("봇", "Bots", "机器人"),
        SB_HOME_CHAT_EXACT => ("홈 채팅", "Home Chat", "主聊天"),
        ERR_UNEXPECTED_RESPONSE => ("예상치 못한 응답을 받았습니다: {detail}", "Unexpected response: {detail}", "收到意外响应：{detail}"),
        SB_RUNS_ON => ("{host}에서 실행 중", "Runs on {host}", "在 {host} 上运行"),
        SB_UP_NEXT_NEW_ONE => ("새 제안 1개 · 클릭해 보기", "1 new suggestion · click to see", "1 条新建议 · 点击查看"),
        SB_UP_NEXT_NEW_MANY => ("새 제안 {n}개 · 클릭해 보기", "{n} new suggestions · click to see", "{n} 条新建议 · 点击查看"),
        PERSONALIZE_SOUL => ("{name}의 SOUL.md 맞춤 설정", "Personalize {name}'s SOUL.md", "自定义 {name} 的 SOUL.md"),
        SB_SCROLL_LEFT => ("왼쪽으로 스크롤 · 숨겨진 봇 {n}개", "Scroll left · {n} hidden", "向左滚动 · 隐藏了 {n} 个机器人"),
        SB_SCROLL_RIGHT => ("오른쪽으로 스크롤 · 숨겨진 봇 {n}개", "Scroll right · {n} hidden", "向右滚动 · 隐藏了 {n} 个机器人"),
        SB_CHAT_ACTIONS => ("채팅 작업", "Chat actions", "聊天操作"),
        SB_HANDED_OVER => ("인계됨", "handed over", "已移交"),
        SB_DISCONNECTED => ("연결 끊김", "Disconnected", "已断开连接"),
        SB_UNREAD => ("읽지 않음", "Unread", "未读"),
        SB_START_FROM_SCRATCH => ("처음부터 시작", "Start from scratch", "从头开始"),
        LOCAL_HOST_NAME => ("이 컴퓨터", "this computer", "此电脑"),
        AVATAR_COLOR_SKY => ("하늘", "Sky", "天蓝"),
        AVATAR_COLOR_WHITE => ("흰색", "White", "白色"),
        AVATAR_COLOR_LAVENDER => ("라벤더", "Lavender", "薰衣草紫"),
        AVATAR_COLOR_PINK => ("분홍", "Pink", "粉色"),
        AVATAR_COLOR_PEACH => ("복숭아", "Peach", "蜜桃橙"),
        AVATAR_COLOR_BUTTER => ("버터", "Butter", "奶油黄"),
        AVATAR_COLOR_SAGE => ("세이지", "Sage", "鼠尾草绿"),
        AVATAR_COLOR_MINT => ("민트", "Mint", "薄荷绿"),
        AVATAR_COLOR_SLATE => ("슬레이트", "Slate", "岩灰"),
        AVATAR_COLOR_GRAPHITE => ("흑연", "Graphite", "石墨灰"),
        AVATAR_COLOR_INK => ("잉크", "Ink", "墨黑"),
    }
    bot_settings_ux {
        DIRTY_LEAVE_DESC => ("저장하지 않은 봇 설정, SOUL.md, 메모리 수정 내용을 버리고 다른 봇으로 이동할까요?", "Discard unsaved bot settings, SOUL.md and memory edits and switch bots?", "要放弃未保存的机器人设置、SOUL.md 和记忆修改并切换机器人吗？"),
        WHILE_RUNNING_HOST => ("{host}에서 Krill이 실행 중이어야 합니다.", "Krill must be running on {host}.", "Krill 必须在 {host} 上运行。"),
        TIDY_NIGHT_LINE_HOST => ("매일 새벽 3시 이후, 또는 {host} 컴퓨터가 깨어난 후", "Each night after 3 AM, or once {host} is awake", "每晚凌晨 3 点后，或在 {host} 唤醒后"),
        TIDY_WEEK_LINE_HOST => ("일주일에 한 번 새벽 3시 이후, 또는 {host} 컴퓨터가 깨어난 후", "Once a week after 3 AM, or once {host} is awake", "每周一次：凌晨 3 点后，或在 {host} 唤醒后"),
        TIDY_EVERY_DESC_HOST => ("그 시간에 {host} 컴퓨터가 잠자기 상태이면 깨어난 후 실행됩니다.", "If {host} is asleep then, it runs once it is awake.", "如果届时 {host} 正在休眠，它会在唤醒后运行。"),
        PAUSED_RUN_TOOLTIP => ("봇이 일시정지되어 있습니다. 먼저 재개하세요.", "Bot is paused. Resume it first to run this.", "机器人已暂停。请先恢复它，再运行此操作。"),
        TOPIC_DISCARD_HINT => ("{topic}.md에 저장하지 않은 변경이 있습니다. 한 번 더 누르면 변경을 버립니다.", "{topic}.md has unsaved changes. Click again to discard them.", "{topic}.md 有未保存的更改。再次点击即可放弃这些更改。"),
        SCHEDULE_REMOVE_CONFIRM => ("다시 눌러 제거", "Click again to remove", "再次点击即可移除"),
        INTERVAL_15M => ("15분", "15m", "15 分钟"),
        INTERVAL_1H => ("1시간", "1h", "1 小时"),
        INTERVAL_6H => ("6시간", "6h", "6 小时"),
        INTERVAL_24H => ("24시간", "24h", "24 小时"),
    }
    other_os {
        REVEAL => ("파일 탐색기에서 보기", "Show in File Explorer", "在文件资源管理器中显示"),
        OPEN_ON_THIS_PC => ("이 PC에서 열기", "Open on This PC", "在此电脑上打开"),
        DOWNLOAD_AND_REVEAL => ("내려받아 파일 탐색기에서 보기", "Download and Show in File Explorer", "下载并在文件资源管理器中显示"),
        HOST_LOCAL => ("내 컴퓨터", "My computer", "我的电脑"),
        THEME_DESC => ("시스템은 OS 설정을 따릅니다.", "System follows the OS setting.", "系统会跟随操作系统设置。"),
        NOTIFICATIONS_DESC => ("에이전트 입력 대기·완료 알림을 보냅니다.", "Notify when an agent waits for input or finishes.", "当智能体等待输入或完成时通知。"),
        KEEP_AWAKE_DESC => ("컴퓨터가 유휴 잠자기에 들어가지 않게 합니다.", "Prevent the computer from idle sleep.", "防止电脑因空闲而睡眠。"),
    }
    mobile {
        TAB => ("모바일", "Mobile", "移动端"),
        TITLE => ("모바일 원격 제어 · QR 페어링", "Mobile remote control · QR pairing", "移动端远程控制 · 二维码配对"),
        PAIR_SECTION => ("휴대폰 페어링 및 연결 경로", "Pair a phone & connection path", "配对手机和连接路径"),
        PAIR_DESC => ("앱 설치(APK) 없이 휴대폰 브라우저에서 열립니다. 카메라가 반응하지 않으면 링크를 복사해 휴대폰에서 여세요(1회용, 곧 만료). QR 경로를 바꿔도 연결된 기기와 다른 경로는 유지됩니다. 이전 QR은 새 QR로 바뀝니다.", "It opens in your phone's browser with no app (APK) to install. If the camera doesn't react, copy the link and open it on your phone (single-use, expires soon). Changing the QR path keeps connected devices and the other route active. The previous QR is replaced.", "无需安装应用（APK），直接在手机浏览器中打开。如果相机没有反应，请复制链接并在手机上打开（一次性，很快过期）。更改二维码路径不会影响已连接的设备和另一条路径。之前的二维码会被替换。"),
        NEW_DEVICE => ("새 기기 연결", "Connect new device", "连接新设备"),
        QR_NEEDS_LOGIN => ("로그인하면 QR을 발급합니다", "Sign in to generate a QR code", "登录后生成二维码"),
        TAILSCALE => ("Tailscale (외부 사설망, VPN)", "Tailscale (private network, VPN)", "Tailscale（私有网络，VPN）"),
        TAILSCALE_DESC => ("같은 Tailscale 사설망에서 백업 연결용 QR을 엽니다. 로그인된 릴레이 연결도 계속 유지합니다.", "Open the backup QR on the same Tailscale network. The signed-in relay stays available.", "在同一 Tailscale 网络中打开备用二维码。已登录的中继仍可使用。"),
        TUNNEL_DESC => ("릴레이를 우선 사용합니다. Tailscale이 연결되어 있으면 백업 경로도 함께 유지합니다.", "Use the relay first and keep a backup path when Tailscale is available.", "优先使用中继；当 Tailscale 可用时保留备用路径。"),
        ACCOUNT_OPTIONAL => ("이 연결은 Google 로그인 없이 사용할 수 있습니다.", "This connection is available without Google sign-in.", "此连接无需 Google 登录即可使用。"),
        ACCOUNT_ERROR => ("Google 로그인 상태를 확인하지 못했습니다. 다시 시도하세요.", "Could not confirm Google sign-in. Try again.", "无法确认 Google 登录状态。请重试。"),
        ACCOUNT_LOGIN => ("Google로 로그인", "Sign in with Google", "使用 Google 登录"),
        ACCOUNT_LOGOUT => ("로그아웃", "Sign out", "退出登录"),
        ACCOUNT_REQUIRED => ("릴레이를 사용하려면 Google로 로그인하세요.", "Sign in with Google to use the relay.", "请使用 Google 登录以使用中继。"),
        ACCOUNT_WAITING => ("브라우저에서 기기 승인을 완료하세요.", "Approve this device in your browser.", "请在浏览器中批准此设备。"),
        ACCOUNT_LOCAL => ("모바일은 로그인 없이 QR 코드로 연결합니다.", "Connect your phone by QR code without signing in.", "无需登录，使用二维码连接手机。"),
        ACCOUNT_REVOKE_FAILED => ("이 기기에서 로그아웃했습니다. 서버 세션 회수는 확인하지 못했습니다.", "Signed out on this device. Server session revocation could not be confirmed.", "已在此设备上退出登录，但无法确认服务器会话是否已撤销。"),
        PREPARING => ("모바일 연결 준비 중…", "Preparing mobile connection…", "正在准备移动端连接…"),
        PREPARING_DESC => ("백그라운드에서 연결하고 있습니다. 다른 연결 방식을 선택하거나 앱을 계속 사용할 수 있습니다.", "Connecting in the background. You can choose another connection mode or keep using the app.", "正在后台连接。你可以选择其他连接模式，或继续使用应用。"),
        AUTO => ("네트워크 자동 선택", "Auto-select network", "自动选择网络"),
        EXPIRES => ("QR 만료까지", "QR expires in", "二维码到期倒计时"),
        COPY => ("페어링 링크 복사", "Copy pairing link", "复制配对链接"),
        COPIED => ("복사됨", "Copied", "已复制"),
        NEW_QR => ("새 QR 발급", "New QR code", "新建二维码"),
        QR_PLACEHOLDER => ("QR 코드가 여기에 표시됩니다", "QR code will appear here", "二维码将在此处显示"),
        REFRESH => ("기기 새로고침", "Refresh devices", "刷新设备"),
        DEVICES_TITLE => ("페어링된 기기, 권한 회수 후 새 QR 필요", "Paired devices, rescan QR after revoking access", "已配对设备，撤销访问权限后需重新扫描二维码"),
        DEVICES_EMPTY => ("아직 페어링된 기기가 없습니다. 아래 QR을 스캔하면 여기에 표시됩니다.", "No devices paired yet. Scan the QR code below to connect.", "尚未配对任何设备。扫描下方二维码进行连接。"),
        REVOKE_ALL => ("전체 기기 해제", "Revoke all devices", "撤销所有设备"),
        REVOKE_ALL_DESC => ("모든 모바일 기기의 접근 권한과 QR을 폐기합니다. 다시 접속하려면 새 QR을 스캔해야 합니다.", "Revoke all mobile access and QR codes. Each device must scan a new QR to reconnect.", "撤销所有移动端访问权限和二维码。每台设备都必须扫描新二维码才能重新连接。"),
        REVOKE => ("접근 권한 회수", "Revoke access", "撤销访问权限"),
        CANCEL_QR => ("QR 취소", "Cancel QR code", "取消二维码"),
        CONNECTED => ("연결됨", "Connected", "已连接"),
        OFFLINE => ("오프라인", "Offline", "离线"),
        PAGE_TITLE => ("휴대폰에서 Krill을 여세요.", "Open Krill on your phone.", "在手机上打开 Krill。"),
        PAGE_DESC => ("휴대폰 카메라로 QR을 스캔하면 앱 설치(APK) 없이 브라우저에서 Krill 모바일이 열리고 이 컴퓨터와 연결됩니다. 카메라가 반응하지 않으면 링크를 복사해 휴대폰에서 여세요(1회용·곧 만료).", "Scan the QR with your phone camera to open Krill Mobile in the browser, paired to this computer, with no app (APK) to install. If the camera doesn't react, copy the link and open it on your phone (single-use, expires soon).", "用手机相机扫描二维码，即可在浏览器中打开已与这台电脑配对的 Krill Mobile，无需安装应用（APK）。如果相机没有反应，请复制链接并在手机上打开（一次性，很快过期）。"),
        PAGE_HOME_TITLE => ("홈 화면에 추가하면 앱처럼 쓸 수 있어요", "Add it to your home screen to use it like an app", "添加到主屏幕，像应用一样使用"),
        PAGE_HOME_DESC => ("Krill이 열리면 아래처럼 홈 화면에 추가하세요. 다음부터는 아이콘만 누르면 주소창 없이 전체 화면으로 바로 열립니다.", "Once Krill opens, add it to your home screen. Next time, just tap the icon to open it full screen without the address bar.", "打开 Krill 后，将它添加到主屏幕。以后只需点按图标，即可全屏打开，不显示地址栏。"),
        PAGE_HOME_IOS => ("iPhone · Safari: QR을 한 번 스캔한 뒤 공유(□↑) → ‘홈 화면에 추가’를 누르고 5분 안에 홈 화면 앱을 여세요. 페어링이 자동으로 이어져 QR을 다시 스캔할 필요가 없습니다.", "iPhone · Safari: Scan the QR once, tap Share (□↑) → ‘Add to Home Screen’, and open the Home Screen app within 5 minutes. Pairing transfers automatically without scanning again.", "iPhone · Safari：扫描一次二维码，点按共享（□↑）→“添加到主屏幕”，并在 5 分钟内打开主屏幕应用。配对会自动转移，无需再次扫描。"),
        PAGE_HOME_ANDROID => ("Android · Chrome: QR을 한 번 스캔한 뒤 설치 알림 또는 오른쪽 위 ⋮ → ‘홈 화면에 추가’를 누르고 5분 안에 홈 화면 앱을 여세요. 페어링이 자동으로 이어져 QR을 다시 스캔할 필요가 없습니다.", "Android · Chrome: Scan the QR once, tap Install or ⋮ at top right → ‘Add to Home screen’, and open the Home Screen app within 5 minutes. Pairing transfers automatically without scanning again.", "Android · Chrome：扫描一次二维码，点按“安装”或右上角 ⋮ →“添加到主屏幕”，并在 5 分钟内打开主屏幕应用。配对会自动转移，无需再次扫描。"),
        PAGE_TUNNEL => ("릴레이 서버", "Relay server", "中继服务器"),
        PAGE_TAILSCALE => ("Tailscale", "Tailscale", "Tailscale"),
        PAGE_MANAGE => ("기기 관리", "Manage devices", "管理设备"),
        PAGE_CLOSE => ("닫기", "Close", "关闭"),
        PAGE_HIDE_SIDEBAR => ("사이드바에서 숨기기", "Hide from sidebar", "从侧边栏隐藏"),
        PAGE_SHOW_SIDEBAR => ("사이드바에 표시", "Show in sidebar", "在侧边栏中显示"),
        PAGE_HIDE_SIDEBAR_TOOLTIP => ("설정 > 모바일에서 변경할 수 있습니다.", "Configure in Settings > Mobile.", "在设置 > 移动端中配置"),
        PAGE_SHOW_SIDEBAR_TOOLTIP => ("사이드바에 바로가기를 다시 추가합니다.", "Adds the shortcut back to the sidebar.", "将快捷方式添加回左侧边栏"),
        SHOW_MOBILE_BUTTON => ("Krill 모바일 버튼 표시", "Show Krill Mobile button", "显示 Krill Mobile 按钮"),
        SHOW_MOBILE_BUTTON_DESC => ("사이드바에 Krill 모바일 바로가기를 표시합니다.", "Show the Krill Mobile shortcut in the sidebar.", "在侧边栏中显示 Krill Mobile 快捷入口。"),
        SHOW_MOBILE_BUTTON_APPEARANCE_DESC => ("사이드바에 Krill 모바일 바로가기를 표시합니다. 숨겨도 명령 팔레트나 설정 > 모바일에서 열 수 있습니다.", "Show the Krill Mobile shortcut in the sidebar. You can still open it from the command palette or Settings > Mobile.", "在侧边栏中显示 Krill Mobile 快捷入口。仍可通过命令面板或“设置 > 移动端”打开。"),
        PAGE_BRAND => ("Krill", "Krill", "Krill"),
        PAGE_PHONE_TITLE => ("연결된 휴대폰", "Paired phones", "已配对的手机"),
        PAGE_PHONE_EMPTY => ("아직 연결된 휴대폰이 없습니다. QR을 스캔하면 여기에 표시됩니다.", "No phones paired yet. They appear here after you scan the QR.", "尚未配对任何手机。扫描二维码后会显示在这里。"),
        PAIRED => ("페어링", "Paired", "配对"),
        LAST_ACTIVE => ("마지막 활동", "Last active", "最后活跃"),
        MINUTES_AGO => ("분 전", "minutes ago", "分钟前"),
        MINUTES_AGO_ONE => ("1분 전", "1 minute ago", "1 分钟前"),
        MINUTES_AGO_MANY => ("{n}분 전", "{n} minutes ago", "{n} 分钟前"),
        HOURS_AGO => ("시간 전", "hours ago", "小时前"),
        HOURS_AGO_ONE => ("1시간 전", "1 hour ago", "1 小时前"),
        HOURS_AGO_MANY => ("{n}시간 전", "{n} hours ago", "{n} 小时前"),
        DAYS_AGO => ("일 전", "days ago", "天前"),
        DAYS_AGO_ONE => ("1일 전", "1 day ago", "1 天前"),
        DAYS_AGO_MANY => ("{n}일 전", "{n} days ago", "{n} 天前"),
        JUST_NOW => ("방금 전", "Just now", "刚刚"),
        NEVER => ("없음", "Never", "从不")
    }
    status {
        PROVIDER_USED_5H => ("5시간 사용", "5h used", "已用 5 小时"),
        PROVIDER_USED_7D => ("7일 사용", "7d used", "已用 7 天"),
        PROVIDER_USE => ("사용", "Use", "使用"),
        PROVIDER_DEFAULT_LOGIN => ("기본 로그인", "Default login", "默认登录"),
        PROVIDER_OPTIONS => ("사용량 초기화", "Usage Reset", "用量重置"),
        PROVIDER_ACCOUNTS_HEADER ["status.provider.accounts_header"] => ("계정 전환", "Switch Account", "切换账户"),
        PROVIDER_OPEN_SETTINGS ["status.provider.open_settings"] => ("계정 설정...", "Account Settings...", "账户设置..."),
        PROVIDER_REFRESH_USAGE ["status.provider.refresh_usage"] => ("사용량 새로고침", "Refresh Usage", "刷新用量"),
        PROVIDER_RESET_USAGE ["status.provider.reset_usage"] => ("사용량 초기화", "Reset Usage", "重置用量"),
        PROVIDER_RESET_USAGE_NONE ["status.provider.reset_usage_none"] => ("사용량 초기화 (크레딧 없음)", "Reset Usage (no credits)", "重置用量（无可用额度）"),
        PROVIDER_RESET_USAGE_INFO ["status.provider.reset_usage_info"] => ("{account}의 5시간·주간 사용량을 초기화합니다. 크레딧 1개를 사용하며 되돌릴 수 없습니다.", "Reset {account}'s 5h/weekly usage. Uses 1 credit and cannot be undone.", "重置 {account} 的 5 小时/每周用量。将消耗 1 个额度，且无法撤销。"),
        PROVIDER_RESET_USAGE_CONFIRM ["status.provider.reset_usage_confirm"] => ("초기화 실행", "Reset now", "立即重置"),
        PROVIDER_RESET_USAGE_CANCEL ["status.provider.reset_usage_cancel"] => ("취소", "Cancel", "取消"),
        PROVIDER_RESET_USAGE_DONE ["status.provider.reset_usage_done"] => ("사용량을 초기화했습니다 ({n}개 창)", "Usage reset ({n} windows)", "用量已重置（{n} 个窗口）"),
        PROVIDER_RESET_USAGE_NOTHING ["status.provider.reset_usage_nothing"] => ("초기화할 사용량 창이 없습니다", "No usage windows to reset", "没有可重置的用量窗口"),
        PROVIDER_RESET_USAGE_NO_CREDIT ["status.provider.reset_usage_no_credit"] => ("사용 가능한 초기화 크레딧이 없습니다", "No reset credits available", "没有可用的重置额度"),
        PROVIDER_RESET_USAGE_AUTH_REQUIRED => ("계정 인증이 만료되었거나 실패했습니다. 다시 로그인한 뒤 시도하세요.", "Authentication failed or expired. Sign in again and retry.", "身份验证失败或已过期。请重新登录后重试。"),
        PROVIDER_RESET_USAGE_RATE_LIMITED => ("사용량 확인 요청이 잠시 제한되었습니다. 잠시 후 다시 시도하세요.", "Usage check is temporarily rate-limited. Wait a moment and try again.", "用量检查暂时受到速率限制。请稍等片刻后重试。"),
        PROVIDER_RESET_USAGE_TIMED_OUT => ("사용량 초기화 응답 시간이 초과되었습니다. 크레딧 차감 여부를 사용량 새로고침으로 먼저 확인하세요.", "Usage reset timed out. Refresh usage to check remaining credits before retrying.", "用量重置超时。重试前请刷新用量以检查剩余额度。"),
        PROVIDER_RESET_USAGE_NETWORK_FAILED => ("사용량 초기화 서버에 연결하지 못했습니다. 네트워크를 확인한 뒤 다시 시도하세요.", "Could not reach the usage reset server. Check your network and retry.", "无法连接用量重置服务器。请检查网络后重试。"),
        PROVIDER_RESET_USAGE_REJECTED => ("사용량 초기화 요청이 거부되었습니다. 사용량을 새로고침해 크레딧 상태를 확인하세요.", "Usage reset request was rejected. Refresh usage to check your credit status.", "用量重置请求被拒绝。请刷新用量以检查额度状态。"),
        PROVIDER_RESET_USAGE_ACCOUNT_MISSING => ("선택한 계정을 찾을 수 없습니다.", "Selected account could not be found.", "找不到所选账户。"),
        PROVIDER_RESET_USAGE_UNSUPPORTED => ("이 계정은 사용량 초기화를 지원하지 않습니다.", "Usage reset is not available for this account.", "此账户不支持重置用量。"),
        PROVIDER_RESET_USAGE_DENIED => ("사용량 초기화 권한이 없습니다.", "Permission denied for usage reset.", "没有重置用量的权限。"),
        PROVIDER_SHOW_IN_STATUS_BAR ["status.provider.show_in_status_bar"] => ("하단바에 표시", "Show in Status Bar", "在状态栏中显示"),
        PROVIDER_STATUS_BAR_SECTION ["status.provider.status_bar_section"] => ("하단바 프로바이더 표시", "Status Bar Providers", "状态栏提供商"),
        PROVIDER_TAB_LOCAL => ("{host} ({count})", "{host} ({count})", "{host}（{count}）"),
        PROVIDER_TAB_REMOTE => ("원격 기기 ({count})", "Remote ({count})", "远程（{count}）"),
        PROVIDER_REMOTE_HINT => ("원격 호스트의 활성 계정을 확인하고 전환합니다.", "Review and switch the active account on each remote host.", "查看并切换每台远程主机上的当前账户。"),
        PROVIDER_SWITCH_NOW => ("이 계정으로 즉시 전환", "Switch to this account", "切换到此账户"),
        PROVIDER_ACTIVE_NOW => ("현재 이 계정으로 작업 중", "Currently active account", "当前使用中的账户"),
        PROVIDER_USAGE_PLENTY => ("여유", "Plenty", "充足"),
        PROVIDER_USAGE_GOOD => ("양호", "Good", "良好"),
        PROVIDER_USAGE_WARN => ("주의", "Caution", "注意"),
        PROVIDER_USAGE_CRITICAL => ("한도 임박", "Near limit", "接近上限"),
    }
    jump {
        PLACEHOLDER => ("채팅, 터미널, 워크스페이스, 작업, 설정 및 동작 검색...", "Search chats, terminals, workspaces, tasks, settings, and actions...", "搜索聊天、终端、工作区、任务、设置和操作..."),
        PLACEHOLDER_COMMANDS => (platform_text!("명령어 검색 (⇧⌘P)", "명령어 검색 (Ctrl+Alt+Shift+P)"), platform_text!("Search commands (⇧⌘P)", "Search commands (Ctrl+Alt+Shift+P)"), platform_text!("搜索命令（⇧⌘P）", "搜索命令（Ctrl+Alt+Shift+P）")),
        PLACEHOLDER_FILES => (platform_text!("파일 열기 (⌘P)", "파일 열기 (Ctrl+Shift+P)"), platform_text!("Open file (⌘P)", "Open file (Ctrl+Shift+P)"), platform_text!("打开文件（⌘P）", "打开文件（Ctrl+Shift+P）")),
        EMPTY => ("일치하는 세션 없음", "No matching sessions", "没有匹配的会话"),
        EMPTY_FILES => ("일치하는 파일 없음", "No matching files", "没有匹配的文件"),
        EMPTY_SUBTITLE => ("다른 검색어나 필터를 시도해 보세요.", "Try a different search term or filter.", "请尝试其他搜索词或筛选条件。"),
        SECTION_ACTIONS => ("액션", "Actions", "操作"),
        SECTION_QUICK_COMMANDS => ("빠른 명령", "Quick commands", "快捷命令"),
        WORKTREE_NEW => ("새 세션", "New session", "新建会话"),
        ACT_NEW_WORKTREE => ("새 워크트리 만들기", "New worktree", "新建工作树"),
        ACT_NEW_TAB => ("새 탭", "New tab", "新标签页"),
        ACT_SPLIT_RIGHT => ("오른쪽에 분할", "Split right", "向右拆分"),
        ACT_SPLIT_DOWN => ("아래에 분할", "Split down", "向下拆分"),
        ACT_OPEN_SETTINGS => ("설정 열기", "Open settings", "打开设置"),
        ACT_TOGGLE_SIDEBAR => ("사이드바 전환", "Toggle sidebar", "切换侧边栏"),
        ACT_TOGGLE_EXPLORER => ("파일 탐색기 전환", "Toggle file explorer", "切换文件资源管理器"),
        ACT_TOGGLE_SEARCH => ("파일 내용 검색 전환", "Toggle search in files", "切换文件内搜索"),
        ACT_TOGGLE_CHAT_VIEW => ("채팅 / 터미널 보기 전환", "Toggle Chat / Terminal view", "切换对话 / 终端视图"),
        ACT_OPEN_CHECKS => ("환경 점검 열기", "Open environment checks", "打开环境检查"),
        ACT_OPEN_DISK => ("디스크 용량 열기", "Open disk usage", "打开磁盘使用情况"),
        ACT_OPEN_AUTOMATIONS => ("자동화 열기", "Open automations", "打开自动化"),
        ACT_OPEN_MOBILE => ("Krill 모바일 열기", "Open Krill Mobile", "打开 Krill 移动端"),
        ACT_EDIT_QUICK_COMMANDS => ("빠른 명령 편집", "Edit quick commands", "编辑快捷命令"),
        ACT_IMPORT_TERMINAL_THEMES => ("터미널 테마 가져오기 (Ghostty, Warp)", "Import terminal themes (Ghostty, Warp)", "导入终端主题（Ghostty、Warp）"),
        RECENT_CHATS_TERMINALS => ("최근 채팅 및 터미널", "Recent Chats & Terminals", "最近的聊天和终端"),
        OPEN_TABS => ("열린 탭", "Open Tabs", "打开标签页"),
        RECENT_WORKSPACES => ("최근 작업 공간", "Recent Workspaces", "最近的工作空间"),
        WORKSPACES => ("작업 공간", "Workspaces", "工作区"),
        CURRENT_TAB => ("현재 탭", "Current Tab", "当前标签页"),
        CURRENT_WORKTREE => ("현재 워크트리", "Current Worktree", "当前工作树"),
        CURRENT_BADGE => ("현재", "Current", "当前"),
        PRIMARY_BADGE => ("기본", "primary", "主要"),
        LOCAL_MAC => (platform_text!("내 Mac", "내 컴퓨터"), platform_text!("My Mac", "My computer"), platform_text!("我的 Mac", "我的电脑")),
        MORE_COUNT => ("{n} 더보기", "{n} more", "另有 {n} 个"),
        SEE_MORE => ("자세히 보기", "See more", "查看更多"),
        FILTER => ("필터", "Filter", "筛选"),
        CLEAR_ALL => ("모두 지우기", "Clear all", "全部清除"),
        FOOTER_OPEN => ("열기", "Open", "打开"),
        FOOTER_CLOSE => ("닫기", "Close", "关闭"),
        FOOTER_MOVE => ("이동", "Move", "移动"),
        FOOTER_FILTER => ("필터", "Filter", "筛选"),
        AGE_UNDER_MIN => ("1분 미만", "<1m", "<1分钟"),
        AGE_MIN => ("{n}분", "{n}m", "{n} 分钟"),
        AGE_HOUR => ("{n}시간", "{n}h", "{n} 小时"),
        AGE_DAY => ("{n}일", "{n}d", "{n} 天"),
    }
    onboarding {
        TITLE => ("Krill 시작하기", "Get started with Krill", "开始使用 Krill"),
        LATER_HINT => ("Esc 키로도 닫을 수 있습니다", "Esc also closes", "按 Esc 也可关闭"),
        NEXT_STEPS_HINT => ("테마·기본 에이전트·알림은 설정에서 바꿀 수 있습니다", "You can change the theme, default agent, and notifications in Settings", "可在设置中更改主题、默认智能体和通知"),
        INSTALL => ("설치", "Install", "安装"),
        COPIED => ("복사됨", "Copied", "已复制"),
        READY => ("설치됨", "Installed", "已安装"),
        HOOK_TITLE => ("{name} 상태 감지 훅을 설치할까요?", "Install status detection hooks for {name}?", "为 {name} 安装状态检测钩子？"),
        HOOK_DETAIL => ("Krill 안에서만 동작하고(MK_PANE_ID 가드) 밖에서는 아무것도 하지 않습니다. 바꾸기 전 파일은 .krill-bak-*로 남고 `krill hook uninstall {id}`로 Krill 항목만 되돌립니다.\n\n{diff}", "Hooks run only inside Krill (MK_PANE_ID guard). Original files are backed up as .krill-bak-*. Use `krill hook uninstall {id}` to remove only Krill entries.\n\n{diff}", "钩子仅在 Krill 内运行（MK_PANE_ID 作为防护）。原始文件会备份为 .krill-bak-*。使用 `krill hook uninstall {id}` 可仅移除 Krill 条目。\n\n{diff}"),
        DIFF_MORE => ("… {n}줄 더 — 전체는 `krill hook install {id} --dry-run`", "… {n} more lines — see all with `krill hook install {id} --dry-run`", "…另有 {n} 行 — 使用 `krill hook install {id} --dry-run` 查看全部"),
        MISSING_BIN => ("{path} 실행 파일이 없습니다 — `cargo build --workspace --bins`를 먼저 실행하세요", "Executable missing: {path} — run `cargo build --workspace --bins` first", "缺少可执行文件：{path} — 请先运行 `cargo build --workspace --bins`"),
        CHECKLIST_RECHECK => ("모두 다시 검사", "Recheck all", "全部重新检查"),
        CHECKING => ("검사 중…", "Checking…", "检查中…"),
        GROUP_REQUIRED => ("필수", "Required", "必需项"),
        GROUP_RECOMMENDED => ("권장", "Recommended", "推荐"),
        GROUP_OPTIONAL => ("선택", "Optional", "可选"),
        BLOCKED_REQUIRED => ("필수 {n}개 실패: {ids}", "{n} required item(s) failing: {ids}", "有 {n} 个必需项失败：{ids}"),
        FIX_COPY => ("복사", "Copy", "复制"),
        FIX_OPEN_SETTINGS => ("설정 열기", "Open Settings", "打开设置"),
        FIX_REVEAL => ("Finder에서 보기", "Reveal in Finder", "在访达中显示"),
        FIX_CHECK => ("검사", "Check", "检查"),
        FIX_ALLOW_NOTIFICATIONS => ("알림 허용", "Allow notifications", "允许通知"),
        HOOK_INSTALLING => ("설치 중…", "Installing…", "正在安装…"),
        HOOK_FAILED => ("실패: {error}", "Failed: {error}", "失败：{error}"),
        DONE_SUMMARY => ("통과 {ok} · 주의 {warn} · 건너뜀 {skip} · 실패 {fail}", "{ok} passed · {warn} warnings · {skip} skipped · {fail} failed", "通过 {ok} · 警告 {warn} · 跳过 {skip} · 失败 {fail}"),
        MENU_OPEN_CHECKS => ("설정 점검…", "Run Checks…", "运行检查…"),
        STATUS_CHECKS_WARN => ("설정 점검 필요", "Checks need attention", "检查需要处理"),
        CHECKS_TITLE => ("설정 점검", "Setup checks", "设置检查"),
        CLOSE => ("닫기", "Close", "关闭"),
        FIX_NOW => ("고치기", "Fix", "修复"),
        CANCEL => ("취소", "Cancel", "取消"),
        DETAILS => ("자세히", "Details", "详情"),
        HOOK_CONFIRM => ("설치 확정", "Confirm install", "确认安装"),
        FIX_ALL => ("모두 자동 설정", "Auto-setup all", "全部自动设置"),
    }
    setup_actions {
        MOVE_TITLE => ("Krill을 응용 프로그램으로 이동", "Move Krill to Applications", "将 Krill 移到“应用程序”"),
        MOVE_DETAIL => ("Finder에서 원본 Krill.app을 /Applications로 끌어 옮긴 뒤 그곳에서 다시 실행하세요. 디스크 이미지에서 실행 중이면 먼저 앱을 복사하세요.", "In Finder, drag the original Krill.app into /Applications, then launch it there. If running from a disk image, copy the app first.", "在访达中，将原始 Krill.app 拖入 /Applications，然后从那里启动。如果正从磁盘映像运行，请先复制应用。"),
        NOTIFICATION_ERROR => ("알림 권한 요청 실패: {error}", "Notification permission request failed: {error}", "通知权限请求失败：{error}"),
        UNSUPPORTED => ("이 항목의 자동 조치를 지원하지 않습니다. 상세 안내를 확인하세요.", "This check has no automatic fix. See its details.", "此检查没有自动修复。请查看详情。"),
        NO_WINDOW => ("동의 창을 열 수 없습니다. 설정 점검 화면에서 다시 시도하세요.", "Cannot open consent. Try again from Settings > Checks.", "无法打开授权窗口。请在“设置 > 检查”中重试。"),
        CANCEL => ("취소", "Cancel", "取消"),
        CANCELLED => ("조치를 취소했습니다. 설정은 변경하지 않았습니다.", "Action cancelled. Settings were not changed.", "操作已取消。设置未更改。"),
        HELPERS_MISSING => ("{path} 실행 파일이 없거나 실행할 수 없습니다. Krill을 다시 설치하세요.", "Executable missing or not executable: {path}. Reinstall Krill.", "可执行文件缺失或无法执行：{path}。请重新安装 Krill。"),
        INVALID_PATH => ("설정 경로는 안전한 절대 경로여야 합니다.", "The configuration path must be a safe absolute path.", "配置路径必须是安全的绝对路径。"),
        CLI_CONFLICT => ("관리 경로의 다른 파일이나 링크를 보존했습니다. 설정 점검에서 경로 충돌을 확인하세요.", "Preserved another file or link in the managed directory. Check the path conflict in Settings.", "已保留受管理目录中的另一个文件或链接。请在设置中检查路径冲突。"),
        CLI_PATH => (
            if cfg!(windows) {
                "사용자 관리 bin 경로가 PATH에 없습니다. PATH 설정을 확인하세요."
            } else {
                "사용자 관리 bin 경로가 로그인 셸 PATH에 없습니다. 셸 PATH에 ~/.local/bin을 추가하세요."
            },
            if cfg!(windows) {
                "The managed bin directory is not on your PATH. Check your PATH setting."
            } else {
                "The managed bin directory is not on your login shell PATH. Add ~/.local/bin to your shell PATH."
            },
            if cfg!(windows) {
                "受管 bin 目录不在 PATH 中。请检查 PATH 设置。"
            } else {
                "受管 bin 目录不在登录 shell 的 PATH 中。请将 ~/.local/bin 添加到 shell PATH。"
            },
        ),
        OPEN_FAILED => (
            platform_text!(
                "시스템 설정 또는 Finder를 열지 못했습니다. 다시 시도하세요.",
                "시스템 설정 또는 파일 탐색기를 열지 못했습니다. 다시 시도하세요."
            ),
            platform_text!(
                "Could not open System Settings or Finder. Try again.",
                "Could not open System Settings or File Explorer. Try again."
            ),
            platform_text!("无法打开系统设置或访达。请重试。", "无法打开系统设置或文件资源管理器。请重试。"),
        ),
        HOOK_ERROR => ("훅 설치 실패: {error}", "Hook installation failed: {error}", "钩子安装失败：{error}"),
        HOOK_CONFLICT => ("기존 {name} 설정과 충돌해 설치하지 않았습니다(파일 변경 없음). 펼쳐서 충돌 항목을 확인하고, 직접 병합하거나 기존 파일을 옮긴 뒤 다시 설치하세요.", "Conflicts with your existing {name} settings, so nothing was installed (no files changed). Expand to see the conflict, merge it manually or move the existing file, then install again.", "与现有的 {name} 设置冲突，因此未安装任何内容（未更改文件）。展开以查看冲突，手动合并或移动现有文件，然后重新安装。"),
        NOTIFICATION_DENIED => ("알림이 허용되지 않았습니다. [설정 열기]에서 Krill 알림을 켜세요.", "Notifications were not allowed. Enable Krill notifications in Settings.", "未允许通知。请在设置中开启 Krill 通知。"),
        NOTIFICATION_UNAVAILABLE => ("알림 권한을 확인할 수 없습니다. 앱 번들에서 다시 시도하세요.", "Cannot check notification permission. Try again in the app bundle.", "无法检查通知权限。请在应用包中重试。"),
        NOTIFICATION_TIMEOUT => ("알림 동의를 기다리는 시간이 지났습니다. 허용한 뒤 다시 검사하세요.", "Notification consent timed out. Allow notifications, then recheck.", "等待通知授权超时。请允许通知，然后重新检查。"),
        ACCESS_DENIED => ("파일 접근이 거부됐습니다. 필요한 폴더 접근을 시스템 설정에서 허용하세요.", "File access was denied. Allow access in System Settings.", "文件访问被拒绝。请在系统设置中允许访问。"),
        HOOK_NEEDED => ("{agent} 상태를 보려면 상태 감지를 켜세요.", "Enable status detection to see {agent} activity.", "启用状态检测以查看 {agent} 活动。"),
        PREPARE_FAILED => ("시작 준비를 마치지 못했습니다: {error}", "Setup could not finish: {error}", "设置未能完成：{error}"),
    }
    checks {
        TITLE_BIN_HELPERS => ("보조 바이너리", "Helper binaries", "辅助二进制文件"),
        TITLE_BIN_VERSION => ("바이너리 버전", "Binary versions", "二进制文件版本"),
        TITLE_STATE_WRITABLE => ("상태 디렉터리 쓰기", "State directory", "状态目录"),
        TITLE_DAEMON_CONNECT => ("데몬 연결", "Daemon connection", "守护进程连接"),
        TITLE_HISTORY_KEY => ("기록 키", "Recording key", "录制密钥"),
        TITLE_SHELL_PATH => ("셸 PATH", "Shell PATH", "Shell 的 PATH"),
        TITLE_GIT => ("Git", "Git", "Git"),
        TITLE_AGENT_ANY => ("에이전트 감지", "Agent detection", "智能体检测"),
        TITLE_CLI_PATH => ("CLI 경로", "CLI path", "CLI 路径"),
        TITLE_HOOK => ("{name} 훅", "{name} hook", "{name} 钩子"),
        TITLE_AGENT => ("{name} 에이전트", "{name} agent", "{name} 智能体"),
        TITLE_APP_LOCATION => ("설치 위치", "Install location", "安装位置"),
        TITLE_APP_NOTIFICATIONS => ("알림 권한", "Notification permission", "通知权限"),
        TITLE_APP_QUARANTINE => ("격리 속성", "Quarantine flag", "隔离属性"),
        TITLE_APP_FOLDERS => ("폴더 접근", "Folder access", "文件夹访问权限"),
        TITLE_APP_FULL_DISK => ("전체 디스크 접근", "Full disk access", "完全磁盘访问权限"),
        DOCTOR_FAILED_SUMMARY => ("점검 실행 실패", "Checks failed to run", "检查运行失败"),
        DOCTOR_FAILED_DETAIL => (
            platform_text!(
                "원인: {cause}. 다음 행동: [모두 다시 검사]를 눌러 보고, 계속 실패하면 Krill을 /Applications에 다시 설치하세요.",
                "원인: {cause}. 다음 행동: [모두 다시 검사]를 눌러 보고, 계속 실패하면 Krill을 다시 설치하세요."
            ),
            platform_text!(
                "Cause: {cause}. Next: press Recheck all; if it keeps failing, reinstall Krill in /Applications.",
                "Cause: {cause}. Next: press Recheck all; if it keeps failing, reinstall Krill."
            ),
            platform_text!("原因：{cause}。下一步：点击“全部重新检查”；如果仍然失败，请重新安装 /Applications 中的 Krill。", "原因：{cause}。下一步：点击“全部重新检查”；如果仍然失败，请重新安装 Krill。"),
        ),
        DOCTOR_CAUSE_MISSING => ("준비된 krill 실행 파일이 없습니다", "the staged krill executable is missing", "暂存的 krill 可执行文件缺失"),
        DOCTOR_CAUSE_SPAWN => ("{path}을(를) 실행하지 못했습니다({error})", "could not run {path} ({error})", "无法运行 {path}（{error}）"),
        DOCTOR_CAUSE_EXIT => ("krill doctor가 보고서 없이 종료 코드 {code}로 끝났습니다 {stderr}", "krill doctor exited with code {code} without a report {stderr}", "krill doctor 以代码 {code} 退出，且未生成报告：{stderr}"),
        DOCTOR_CAUSE_FORMAT => ("krill doctor 출력 형식을 읽지 못했습니다(앱과 krill 버전이 다를 수 있음)", "could not read the krill doctor output (app and krill versions may differ)", "无法读取 krill doctor 的输出（应用与 krill 版本可能不一致）"),
        D_HELPERS_OK => ("krill-holder와 krilld가 있습니다", "krill-holder and krilld are present", "krill-holder 和 krilld 均存在"),
        D_HELPERS_OK_SHORT => ("보조 바이너리가 있습니다", "helpers are present", "辅助二进制文件均存在"),
        D_HELPERS_FAIL => ("krill-holder 또는 krilld가 없거나 실행할 수 없습니다", "krill-holder or krilld is missing or not executable", "krill-holder 或 krilld 缺失，或无法执行"),
        D_HELPERS_MISSING => ("{what}이(가) 없거나 실행할 수 없습니다(Krill을 다시 설치하세요)", "{what} missing or not executable (reinstall Krill)", "{what} 缺失或无法执行（请重新安装 Krill）"),
        D_REINSTALL => ("Krill을 다시 설치하세요", "reinstall Krill", "重新安装 Krill"),
        D_VERSION_SKIP => ("데몬에 연결하지 못해 버전을 비교하지 않았습니다", "daemon unreachable, versions not compared", "守护进程不可达，未比较版本"),
        D_VERSION_NOT_COMPARED => ("버전을 비교하지 않았습니다", "versions not compared", "未比较版本"),
        D_VERSION_CALL_FAILED => ("--version 호출에 실패했습니다", "a --version call failed", "调用 --version 失败"),
        D_MISSING_HOOK_PLAN => ("훅 설치 계획이 없습니다", "missing hook plan", "缺少钩子计划"),
        D_VERSION_SKIP_DETAIL => ("데몬 연결을 먼저 해결하세요", "fix daemon.connect first", "请先修复 daemon.connect"),
        D_VERSION_OK => ("바이너리 버전이 같습니다", "binaries are the same version", "二进制文件版本相同"),
        D_VERSION_DIFF => ("krill과 krilld 빌드가 다릅니다", "krill and krilld builds differ", "krill 与 krilld 的构建版本不同"),
        D_VERSION_DIFF_DETAIL => ("krill {krill} ≠ krilld {krilld}(Krill을 다시 설치하세요)", "krill {krill} != krilld {krilld} (reinstall Krill)", "krill {krill} != krilld {krilld}（请重新安装 Krill）"),
        D_STATE_OK => ("상태 디렉터리에 쓸 수 있습니다", "state directory is writable", "状态目录可写"),
        D_STATE_FAIL => ("상태 디렉터리에 쓸 수 없습니다", "state directory is not writable", "状态目录不可写"),
        D_STATE_FAIL_DETAIL => ("{path}에 쓸 수 없습니다(소유자 확인: ls -ld)", "{path} is not writable (check owner: ls -ld)", "{path} 不可写（请检查所有者：ls -ld）"),
        D_DAEMON_OK => ("krilld에 연결됐습니다", "connected to krilld", "已连接到 krilld"),
        D_DAEMON_FAIL => ("krilld와 통신할 수 없습니다", "cannot talk to krilld", "无法与 krilld 通信"),
        D_DAEMON_SKIP => ("데몬 연결 검사를 건너뛰었습니다", "daemon connection skipped", "已跳过守护进程连接检查"),
        D_HOLDER_UNKNOWN => ("holder 상태를 알 수 없습니다", "holder state is unknown", "holder 状态未知"),
        D_HOLDER_UNKNOWN_DETAIL => ("데몬에 연결할 수 없거나 검사를 건너뛰었습니다", "daemon is unreachable or checks were skipped", "守护进程不可达或检查已跳过"),
        D_HOLDER_OK => ("krill-holder가 연결돼 있습니다", "krill-holder is connected", "已连接 krill-holder"),
        D_HOLDER_OK_DETAIL => ("세션을 holder가 소유하고 있습니다", "sessions are owned by the holder", "会话由 holder 持有"),
        D_HOLDER_LOST => ("krill-holder를 잃었습니다", "krill-holder is lost", "krill-holder 已丢失"),
        D_HOLDER_LOST_DETAIL => ("세션은 보관된 마스터 파일 디스크립터로 계속 실행되지만, 새 holder가 인계받기 전에 krilld가 재시작하면 세션을 잃을 수 있습니다. 아무 krill 명령(예: `krill ls`)이나 실행해 새 holder를 띄우세요", "sessions keep running on kept master file descriptors, but if krilld restarts before a new holder takes over, sessions may be lost; run any krill command (e.g. `krill ls`) to launch a new holder", "会话会依靠保留的主文件描述符继续运行，但如果 krilld 在新 holder 接管前重启，会话可能丢失；请运行任意 krill 命令（例如 `krill ls`）以启动新的 holder"),
        D_HISTORY_OFF => ("디스크 기록이 꺼져 있습니다", "disk recording is off", "磁盘录制已关闭"),
        D_HISTORY_OFF_DETAIL => ("history.toml에 recording = false", "recording = false in history.toml", "history.toml 中 recording = false"),
        D_HISTORY_WARN => ("세그먼트 키에 접근할 수 없습니다", "segment key is not accessible", "无法访问分段密钥"),
        D_HISTORY_WARN_DETAIL => (
            platform_text!(
                "기록을 쓸 수 없습니다. history.toml을 확인하고 키체인에서 세그먼트 키 잠금을 풀거나 복원한 뒤 krilld를 다시 시작하세요",
                "기록을 쓸 수 없습니다. history.toml을 확인하고 OS 자격 증명 저장소에서 세그먼트 키를 복원한 뒤 krilld를 다시 시작하세요"
            ),
            platform_text!(
                "recording unavailable; check history.toml and unlock/restore the segment key in Keychain, then restart krilld",
                "recording unavailable; check history.toml and restore the segment key in the OS credential store, then restart krilld"
            ),
            platform_text!("录制不可用；请检查 history.toml，并在钥匙串中解锁并恢复分段密钥，然后重启 krilld", "录制不可用；请检查 history.toml，并在操作系统凭据存储中恢复分段密钥，然后重启 krilld"),
        ),
        D_HISTORY_OK => ("세그먼트 키에 접근할 수 있습니다", "segment key is accessible", "分段密钥可访问"),
        D_HISTORY_OK_DETAIL => ("기록 경고 없음", "no recording warning", "没有录制警告"),
        D_SHELL_OK => ("로그인 셸 PATH를 읽었습니다", "login shell PATH resolved", "已解析登录 Shell 的 PATH"),
        D_SHELL_OK_DETAIL => ("에이전트 감지에 로그인 셸 PATH를 씁니다", "agent detection uses the login shell PATH", "智能体检测使用登录 Shell 的 PATH"),
        D_SHELL_FAIL => ("로그인 셸 PATH를 읽지 못했습니다", "login shell PATH unavailable", "无法获取登录 Shell 的 PATH"),
        D_SHELL_FAIL_DETAIL => ("로그인 셸이 5초 안에 응답하지 않았습니다. 에이전트 감지가 틀릴 수 있습니다", "login shell did not answer within 5s; agent detection may be wrong", "登录 Shell 未在 5 秒内响应；智能体检测结果可能有误"),
        D_GIT_OK => ("git이 설치돼 있습니다", "git is installed", "已安装 git"),
        D_GIT_WARN => ("git이 설치돼 있지 않습니다", "git is not installed", "未安装 git"),
        D_GIT_WARN_DETAIL => (
            if cfg!(target_os = "macos") {
                "`git --version` 실행 실패(Xcode 명령행 도구를 설치하세요)"
            } else if cfg!(windows) {
                "`git --version` 실행 실패(Git for Windows를 설치하세요)"
            } else {
                "`git --version` 실행 실패(git을 설치하세요)"
            },
            if cfg!(target_os = "macos") {
                "`git --version` failed (install Xcode Command Line Tools)"
            } else if cfg!(windows) {
                "`git --version` failed (install Git for Windows)"
            } else {
                "`git --version` failed (install git)"
            },
            if cfg!(target_os = "macos") {
                "`git --version` 执行失败（请安装 Xcode 命令行工具）"
            } else if cfg!(windows) {
                "`git --version` 执行失败（请安装 Git for Windows）"
            } else {
                "`git --version` 执行失败（请安装 git）"
            },
        ),
        D_GIT_WARN_DETAIL_WIN => ("`git --version` 실행 실패(Git for Windows를 설치하세요)", "`git --version` failed (install Git for Windows)", "`git --version` 执行失败（请安装 Git for Windows）"),
        D_AGENTS_FOUND => ("에이전트 {n}개 감지", "{n} agent(s) found", "找到 {n} 个智能体"),
        D_AGENTS_NONE => ("감지된 에이전트가 없습니다", "no agent detected", "未检测到智能体"),
        D_AGENTS_NONE_DETAIL => ("로그인 셸 PATH에서 기본 프로필 에이전트를 찾지 못했습니다", "no built-in profile agent found on the login shell PATH", "在登录 Shell 的 PATH 中未找到内置配置中的智能体"),
        D_AGENT_DETECTED => ("{name} 감지됨", "{name} detected", "已检测到 {name}"),
        D_VERSION_UNKNOWN => ("버전 모름", "version unknown", "版本未知"),
        D_HOOK_NO_AGENT => ("{name} 에이전트가 설치돼 있지 않습니다", "{name} agent is not installed", "未安装 {name} 智能体"),
        D_HOOK_NO_AGENT_DETAIL => ("훅 검사는 에이전트가 설치돼 있어야 합니다", "hook check needs the agent installed", "钩子检查需要先安装该智能体"),
        D_HOOK_OK => ("{name} 훅이 설치돼 있습니다", "{name} hook is installed", "已安装 {name} 钩子"),
        D_HOOK_OK_DETAIL => ("설치 영수증이 있습니다", "receipt recorded", "已记录回执"),
        D_HOOK_WARN => ("{name} 훅이 설치돼 있지 않습니다", "{name} hook is not installed", "未安装 {name} 钩子"),
        D_HOOK_WARN_DETAIL => ("설치 영수증이 없습니다", "receipt not found", "未找到回执"),
        D_CLI_OK => ("PATH의 krill이 이 설치본입니다", "PATH krill is this installation", "PATH 中的 krill 就是当前安装版本"),
        D_CLI_CONFLICT => ("PATH에 다른 krill이 있습니다", "another krill is on PATH", "PATH 中还有另一个 krill"),
        D_CLI_CONFLICT_DETAIL => ("{path}(덮어쓰지 않음)", "{path} (not overwritten)", "{path}（未覆盖）"),
        D_CLI_MISSING => ("PATH에 krill이 없습니다", "krill is not on PATH", "PATH 中没有 krill"),
        STATUS_SKIPPED => ("건너뜀", "Skipped", "已跳过"),
    }
    shell {
        APP_TITLE => ("Krill", "Krill", "Krill"),
        PANE => ("터미널", "Terminal", "终端"),
        NEW_TAB => (platform_text!("새 탭 (⌘T)", "새 탭 (Ctrl+Shift+T)"), platform_text!("New tab (⌘T)", "New tab (Ctrl+Shift+T)"), platform_text!("新建标签页（⌘T）", "新建标签页（Ctrl+Shift+T）")),
        SPLIT_RIGHT => (platform_text!("좌우 분할 (⌘D)", "좌우 분할 (Ctrl+Shift+D)"), platform_text!("Split right (⌘D)", "Split right (Ctrl+Shift+D)"), platform_text!("向右拆分（⌘D）", "向右拆分（Ctrl+Shift+D）")),
        SPLIT_DOWN => (platform_text!("상하 분할 (⇧⌘D)", "상하 분할 (Ctrl+Alt+Shift+D)"), platform_text!("Split down (⇧⌘D)", "Split down (Ctrl+Alt+Shift+D)"), platform_text!("向下拆分（⇧⌘D）", "向下拆分（Ctrl+Alt+Shift+D）")),
        CLOSE_TAB => (platform_text!("탭 닫기 (⇧⌘W)", "탭 닫기 (Ctrl+Alt+Shift+W)"), platform_text!("Close tab (⇧⌘W)", "Close tab (Ctrl+Alt+Shift+W)"), platform_text!("关闭标签页（⇧⌘W）", "关闭标签页（Ctrl+Alt+Shift+W）")),
        TOGGLE_SIDEBAR => (platform_text!("사이드바 토글 (⌘B)", "사이드바 토글 (Ctrl+Shift+B)"), platform_text!("Toggle sidebar (⌘B)", "Toggle sidebar (Ctrl+Shift+B)"), platform_text!("切换侧边栏（⌘B）", "切换侧边栏（Ctrl+Shift+B）")),
        TOGGLE_PANEL => (platform_text!("오른쪽 패널 토글 (⌥⌘B)", "오른쪽 패널 토글 (Ctrl+Alt+B)"), platform_text!("Toggle right panel (⌥⌘B)", "Toggle right panel (Ctrl+Alt+B)"), platform_text!("切换右侧面板（⌥⌘B）", "切换右侧面板（Ctrl+Alt+B）")),
        TOGGLE_CHAT_VIEW => ("채팅 / 터미널 보기 전환", "Toggle Chat / Terminal view", "切换对话 / 终端视图"),
        CONTINUE_IN_TERMINAL => ("터미널 에이전트로 계속", "Continue with Terminal Agent", "使用终端智能体继续"),
        VIEW_TERM => ("터미널", "Term", "终端"),
        VIEW_CHAT => ("채팅", "Chat", "聊天"),
        JUMP_TOOLTIP => (platform_text!("세션으로 이동 (⌘J)", "세션으로 이동 (Ctrl+Shift+J)"), platform_text!("Jump to session (⌘J)", "Jump to session (Ctrl+Shift+J)"), platform_text!("跳转到会话（⌘J）", "跳转到会话（Ctrl+Shift+J）")),
        MORE_ACTIONS => ("더보기", "More actions", "更多操作"),
        OPEN_FOLDER => ("폴더 열기…", "Open folder…", "打开文件夹…"),
        CONNECTING => ("세션에 연결하는 중…", "Connecting to session…", "正在连接到会话…"),
        AGENTS => ("에이전트 새 세션", "New agent session", "新建智能体会话"),
        NEW_SESSION => ("새 세션", "New session", "新建会话"),
        NEW_TERMINAL => ("터미널", "Terminal", "终端"),
        ACCOUNT_DEFAULT => ("기본 계정으로 시작", "Start with default account", "使用默认账户启动"),
        ACCOUNT_LIMIT_CLEARS => ("한도 재평가까지 {seconds}초", "Rate limit re-evaluates in {seconds}s", "将在 {seconds} 秒后重新评估限额"),
        PERMISSION => ("새 에이전트 권한", "New agent permissions", "新智能体权限"),
        MANUAL => ("Manual · 매번 확인", "Manual · Ask each time", "手动 · 每次询问"),
        YOLO => ("YOLO · 확인 건너뜀", "YOLO · Skip approval", "YOLO · 跳过审批"),
        YOLO_TOGGLE => ("새 에이전트 세션의 권한을 전환합니다. YOLO는 지원하는 에이전트의 권한 확인을 건너뜁니다. 기존 세션은 바뀌지 않습니다.", "Change permissions for new agent sessions. YOLO skips permission approval for supported agents. Existing sessions keep their permissions.", "更改新智能体会话的权限。YOLO 会为支持的智能体跳过权限审批。现有会话保留其权限。"),
        COLD => ("프로세스가 끝난 세션의 마지막 화면입니다(읽기 전용).", "Last screen of an ended session (read only).", "已结束会话的最后画面（只读）。"),
        START_NO_HOLDER => ("세션을 만들 수 없습니다. 세션 보관 프로세스(krill-holder)가 연결되지 않았습니다. 터미널에서 krill doctor로 점검하세요.", "Can't create a session: the session keeper (krill-holder) isn't connected. Run krill doctor in a terminal to check.", "无法创建会话：会话保活进程（krill-holder）未连接。请在终端中运行 krill doctor 进行检查。"),
        START_UNKNOWN_AGENT => ("이 에이전트 설정을 찾지 못했습니다. 설정 › 에이전트에서 확인한 뒤 다시 시작하세요.", "Couldn't find this agent's profile. Check Settings › Agents, then restart.", "找不到此智能体的配置。请在设置 › 智能体中检查，然后重启。"),
        START_UNCONFIRMED => ("새 세션이 만들어졌는지 확인하지 못했습니다. 다른 세션을 열기 전에 사이드바에서 기존 세션을 확인하세요.", "Could not confirm whether the new session was created. Check the sidebar for existing sessions before opening another.", "无法确认是否已创建新会话。在打开另一个会话前，请在侧边栏中检查现有会话。"),
        CLOSE_PANE => ("칸 닫기", "Close pane", "关闭窗格"),
        LAYOUT_RECOVERED => ("레이아웃을 복원하지 못했습니다. 원본은 .corrupt 파일로 보존했습니다", "Could not restore layout. The original was preserved as a .corrupt file.", "无法恢复布局。原始布局已保存为 .corrupt 文件。"),
        LAYOUT_UNREADABLE => ("레이아웃을 읽거나 보존하지 못했습니다. 원본 보호를 위해 레이아웃 저장을 중단했습니다", "Could not read or preserve layout. Saving is paused to protect the original.", "无法读取或保留布局。为保护原始布局，已暂停保存。"),
        RESTART => ("다시 시작", "Restart", "重新启动"),
        COPY => ("복사", "Copy", "复制"),
        COPY_CLEAN => ("깔끔하게 복사", "Smart Copy", "智能复制"),
        PASTE => ("붙여넣기", "Paste", "粘贴"),
        FORK_SESSION => ("에이전트 세션 포크", "Fork agent session", "分叉智能体会话"),
        CONTINUE_IN_NEW_SESSION => ("새 세션에 이어하기…", "Continue in new session…", "在新会话中继续…"),
        HANDOFF_SENT => ("핸드오프 → {agent} (클립보드에 맥락 복사됨)", "Handoff → {agent} (context copied to clipboard)", "已交接 → {agent}（上下文已复制到剪贴板）"),
        DAEMON_UP => ("데몬 연결됨", "Daemon connected", "守护进程已连接"),
        DAEMON_CONNECTING => ("데몬 재연결 중…", "Reconnecting to daemon…", "正在重新连接守护进程…"),
        DAEMON_FAILED => ("데몬 오류", "Daemon error", "守护进程错误"),
        SESSION_CLOSE_FAILED => ("세션을 종료하지 못했습니다.", "Could not close the session.", "无法关闭会话。"),
        WORKER_RETAIN_FAILED => ("워커 세션을 유지하지 못했습니다.", "Could not keep the worker session open.", "无法保持工作者会话打开。"),
        EXECUTION_LOCATION => ("실행 위치", "Execution location", "执行位置"),
        HOST_LOCAL => ("내 Mac", "My Mac", "我的 Mac"),
        PIN_TAB => ("탭 고정", "Pin Tab", "固定标签"),
        UNPIN_TAB => ("탭 고정 해제", "Unpin Tab", "取消固定标签"),
        TAB_COLOR => ("탭 색상", "Tab Color", "标签颜色"),
        COLOR_NONE => ("없음", "None", "无"),
        COLOR_BLUE => ("파랑", "Blue", "蓝色"),
        COLOR_PURPLE => ("보라", "Purple", "紫色"),
        COLOR_PINK => ("분홍", "Pink", "粉色"),
        COLOR_RED => ("빨강", "Red", "红色"),
        COLOR_ORANGE => ("주황", "Orange", "橙色"),
        COLOR_YELLOW => ("노랑", "Yellow", "黄色"),
        COLOR_GREEN => ("초록", "Green", "绿色"),
        COLOR_TEAL => ("청록", "Teal", "青色"),
        COLOR_GRAY => ("회색", "Gray", "灰色"),
        CLOSE_TAB_MENU => ("닫기", "Close", "关闭"),
        CLOSE_OTHER_TABS => ("다른 탭 모두 닫기", "Close Others", "关闭其他"),
        CLOSE_TABS_TO_RIGHT => ("오른쪽 탭 닫기", "Close Tabs to the Right", "关闭右侧标签页"),
        CLOSE_TABS_TO_LEFT => ("왼쪽 탭 닫기", "Close Tabs to the Left", "关闭左侧标签页"),
        RENAME_TAB => ("탭 이름 변경", "Rename Tab", "重命名标签页"),
        RENAME_PANE => ("칸 이름 변경", "Rename Pane", "重命名窗格"),
        CLOSE_ALL_EDITOR_TABS => ("모든 에디터 탭 닫기", "Close All Editor Tabs", "关闭所有编辑器标签页"),
        SCROLL_TO_BOTTOM => ("맨 아래로", "Scroll to bottom", "滚动到底部"),
        PINNED_CLOSE_TITLE => ("고정된 탭을 닫을까요?", "Close pinned tab?", "关闭固定的标签页？"),
        PINNED_CLOSE_DETAIL => ("'{title}' 탭은 고정되어 있습니다. 그래도 닫을까요?", "'{title}' is pinned. Are you sure you want to close it?", "“{title}”已固定。确定要关闭吗？"),
        PINNED_CLOSE_CONFIRM => ("탭 닫기", "Close Tab", "关闭标签页"),
        PINNED_CLOSE_CANCEL => ("취소", "Cancel", "取消"),
        RECENT_TABS_TITLE => ("최근 탭 (Ctrl+Tab)", "Recent Tabs (Ctrl+Tab)", "最近使用的标签页（Ctrl+Tab）"),
        RECENT_ALL_WORKSPACES => ("모든 워크스페이스", "All workspaces", "所有工作区"),
        HOST_SESSIONS_RECONNECTING => ("{host}: 세션에 다시 연결하는 중…", "{host}: Reconnecting sessions…", "{host}：正在重新连接会话…"),
        AGENT_STARTUP_STALLED => ("에이전트가 시작되지 않았습니다. 셸 시작 파일에서 {command} 명령이 멈춰 있습니다.", "The agent has not started. A shell startup file is stuck at {command}.", "智能体尚未启动。某个 shell 启动文件卡在 {command}。"),
        EMPTY_NEW_AGENT => ("새 에이전트", "New agent", "新智能体"),
        EMPTY_TAGLINE => ("앱을 닫거나 업데이트해도 세션은 계속 실행됩니다", "Sessions keep running when you close or update the app", "关闭或更新应用后，会话仍会继续运行"),
        EMPTY_OPEN_FILE => ("파일 열기", "Open file", "打开文件"),
        EMPTY_WORKSPACE_CAPTION => ("이 워크스페이스에 열린 탭이 없습니다", "No open tabs in this workspace", "此工作区中没有打开的标签页"),
        EMPTY_REOPEN_CLOSED_TAB => ("닫은 탭 다시 열기", "Reopen closed tab", "重新打开已关闭的标签页"),
        WELCOME_TITLE => ("Krill 시작하기", "Getting started", "入门"),
        WELCOME_DISMISS => ("닫기", "Dismiss", "关闭"),
        WELCOME_ALIVE_TITLE => ("앱을 닫아도 세션은 계속 돕니다", "Sessions outlive the app", "会话不会随应用退出"),
        WELCOME_ALIVE_BODY => ("앱을 닫거나 업데이트해도, 앱이 멈춰도 에이전트는 계속 일합니다. 다시 열면 그대로 이어집니다.", "Close, update, or crash the app and your agents keep working. Open it again to pick up where you left off.", "关闭、更新应用或应用崩溃后，智能体仍会继续工作。再次打开应用即可从中断处继续。"),
        WELCOME_JUMP_TITLE => ("키 하나로 모두 찾기", "One key finds everything", "一键查找所有内容"),
        WELCOME_JUMP_BODY => ("세션, 워크트리, 파일을 이름으로 찾아 바로 이동합니다.", "Find sessions, worktrees, and files by name and jump straight to them.", "按名称查找会话、工作树和文件，并直接跳转到它们。"),
        WELCOME_REMOTE_TITLE => ("다른 컴퓨터와 폰 연결", "Connect other computers and your phone", "连接其他电脑和手机"),
        WELCOME_REMOTE_BODY => ("SSH나 초대 링크로 다른 컴퓨터를, QR 코드로 폰을 연결해 어디서든 세션을 봅니다.", "Add computers over SSH or an invitation link, and pair your phone with a QR code.", "通过 SSH 或邀请链接添加电脑，并使用二维码配对手机。"),
        WELCOME_REMOTE_BUTTON => ("원격 연결", "Add computer", "添加电脑"),
        WELCOME_MOBILE_BUTTON => ("폰 연결", "Pair phone", "配对手机"),
        WELCOME_CLI_TITLE => ("터미널에서도 krill", "krill in any terminal", "在任意终端中使用 krill"),
        WELCOME_CLI_BODY => ("krill ls로 세션을 보고 krill read로 화면을 읽습니다. 에이전트도 같은 명령으로 다른 에이전트를 다룹니다.", "krill ls lists sessions and krill read shows their screens. Your agents can use the same commands to run other agents.", "krill ls 列出会话，krill read 显示会话画面。你的智能体也可以使用这些命令来运行其他智能体。"),
        SHORTCUT_NEW_TAB => (platform_text!("⌘T", "Ctrl+Shift+T"), platform_text!("⌘T", "Ctrl+Shift+T"), platform_text!("⌘T", "Ctrl+Shift+T")),
        SHORTCUT_NEW_AGENT_TAB => (platform_text!("⌘⌥T", "Ctrl+Alt+T"), platform_text!("⌘⌥T", "Ctrl+Alt+T"), platform_text!("⌘⌥T", "Ctrl+Alt+T")),
        SHORTCUT_QUICK_OPEN => (platform_text!("⌘P", "Ctrl+Shift+P"), platform_text!("⌘P", "Ctrl+Shift+P"), platform_text!("⌘P", "Ctrl+Shift+P")),
        SHORTCUT_REOPEN_CLOSED_TAB => (platform_text!("⇧⌘T", "Ctrl+Alt+Shift+T"), platform_text!("⇧⌘T", "Ctrl+Alt+Shift+T"), platform_text!("⇧⌘T", "Ctrl+Alt+Shift+T")),
        SIDEBAR_NO_WINDOW => ("창을 사용할 수 없어 작업을 건너뜁니다", "Window unavailable; action skipped", "窗口不可用，已跳过操作"),
        PANE_SELECT_ALL => ("전체 선택", "Select all", "选择全部"),
        PANE_CLEAR => ("화면 지우기", "Clear screen", "清屏"),
        TERMINAL_OPEN_FILE => ("Krill에서 열기", "Open in Krill", "在 Krill 中打开"),
        PANE_ZOOM_TOGGLE => ("칸 확대 전환", "Toggle pane zoom", "切换窗格缩放"),
        PANE_ZOOM => ("칸 확대", "Zoom pane", "缩放窗格"),
        PANE_UNZOOM => ("확대 해제", "Unzoom pane", "取消缩放窗格"),
        ZOOMED_BADGE => ("확대됨", "Zoomed", "已缩放"),
        RUNNING_CLOSE_TITLE => ("실행 중인 작업을 닫을까요?", "Close while running?", "运行时关闭？"),
        RUNNING_CLOSE_DETAIL => ("'{title}'에서 에이전트가 실행 중입니다. 닫으면 작업이 중단될 수 있습니다.", "An agent is still running in '{title}'. Closing may interrupt its work.", "“{title}”中仍有智能体在运行。关闭可能会中断其工作。"),
        RUNNING_CLOSE_PROCESS_DETAIL => ("'{title}'에서 '{process}' 프로세스가 실행 중입니다. 닫으면 작업이 중단될 수 있습니다.", "'{process}' is still running in '{title}'. Closing may interrupt its work.", "“{title}”中的“{process}”仍在运行。关闭可能会中断其工作。"),
        RUNNING_CLOSE_CONFIRM => ("닫기", "Close", "关闭"),
        RUNNING_CLOSE_CANCEL => ("취소", "Cancel", "取消"),
        DONT_ASK_AGAIN => ("다시 묻지 않기", "Don't ask again", "不再询问"),
        STALE_ACCOUNT_BANNER => ("{prev} 계정으로 실행 중입니다. {next} 계정으로 전환할 수 있습니다.", "Running on {prev}, switch to {next}", "正在使用 {prev}，切换到 {next}"),
        STALE_ACCOUNT_SWITCH_BTN => ("전환", "Switch", "切换"),
        STALE_ACCOUNT_KEEP_BTN => ("유지", "Keep", "保留"),
        ACCOUNT_SWITCHING_BANNER => ("{next} 계정으로 전환 중입니다...", "Switching to {next}...", "正在切换到 {next}…"),
        ACCOUNT_SWITCHING_AFTER_TURN_BANNER => ("현재 응답이 끝나면 {next} 계정으로 전환합니다.", "Will switch to {next} once the current turn finishes.", "当前回合结束后将切换到 {next}。"),
        ACCOUNT_SWITCH_CANCEL_BTN => ("전환 취소", "Cancel switch", "取消切换"),
        ACCOUNT_SWITCH_FAILED_BANNER => ("{next} 계정으로 전환하지 못했습니다.", "Could not switch to {next}.", "无法切换到 {next}。"),
        ACCOUNT_SWITCH_FAILED_DETAIL_BANNER => ("{next} 계정으로 전환하지 못했습니다: {error}", "Could not switch to {next}: {error}", "无法切换到 {next}：{error}"),
        LAUNCHER_TAB_TITLE => ("새 탭", "New tab", "新标签页"),
        LAUNCHER_SEARCH_PLACEHOLDER => ("에이전트 및 파일 검색", "Search agents and files", "搜索智能体和文件"),
        LAUNCHER_BOT_SEARCH_PLACEHOLDER => ("파일 및 터미널 검색", "Search files and terminal", "搜索文件和终端"),
        LAUNCHER_NEW_NAMED_AGENT => ("새 {agent} 에이전트", "New {agent} agent", "新建 {agent} 智能体"),
        LAUNCHER_NEW_AGENT => ("새 에이전트", "New Agent", "新建智能体"),
        LAUNCHER_CHOOSE_AGENT => ("에이전트 선택", "Choose agent", "选择智能体"),
        LAUNCHER_TERMINAL => ("터미널", "Terminal", "终端"),
        LAUNCHER_CLOSE_PANE => ("칸 닫기", "Close pane", "关闭窗格"),
        LAUNCHER_CLOSE_SPLIT_PANE => ("분할 칸 닫기", "Close split pane", "关闭拆分窗格"),
        LAUNCHER_PANE_ACTIONS => ("칸 작업", "Pane Actions", "窗格操作"),
        LAUNCHER_GROUP_AGENTS => ("에이전트", "Agents", "智能体"),
        LAUNCHER_GROUP_NEW => ("새로 만들기", "New", "新建"),
        LAUNCHER_GROUP_FILES => ("파일", "Files", "文件"),
        LAUNCHER_NO_MATCHES => ("일치하는 항목 없음", "No matches", "没有匹配项"),
        LAUNCHER_ALIAS_CLAUDE => ("클로드 챗 채팅", "claude anthropic chat", "claude anthropic 对话"),
        LAUNCHER_ALIAS_CODEX => ("코덱스 챗 채팅", "codex openai gpt chat", "codex openai gpt 对话"),
        LAUNCHER_ALIAS_AGY => ("안티그래비티 제미나이", "agy antigravity gemini", "agy antigravity gemini"),
        LAUNCHER_ALIAS_OPENCODE => ("오픈코드", "opencode", "opencode"),
        LAUNCHER_ALIAS_CURSOR => ("커서", "cursor", "cursor"),
        LAUNCHER_ALIAS_PI => ("파이", "pi π", "pi π"),
        LAUNCHER_ALIAS_AGENT => ("에이전트 챗 채팅", "agent chat", "智能体 对话"),
        LAUNCHER_ALIAS_TERMINAL => ("터미널 셸 쉘", "terminal shell", "终端 shell"),
    }
    detached {
        TITLE => ("분리된 세션", "Detached sessions", "已分离的会话"),
        SUBTITLE => ("탭 밖에서 계속 실행 중", "Running outside tabs", "在标签页外运行"),
        EXITED => ("종료됨", "Exited", "已退出"),
        CLOSE => ("닫기", "Close", "关闭"),
        SESSION_EXITED => ("세션 {id} · {state}", "Session {id} · {state}", "会话 {id} · {state}"),
        SESSION_PID => ("세션 {id} · pid {pid}", "Session {id} · pid {pid}", "会话 {id} · pid {pid}"),
    }
    security {
        APP_MENU => ("Krill", "Krill", "Krill"),
        SECURE_KEYBOARD_MENU => ("보안 키보드 입력 (Secure Keyboard Entry)", "Secure Keyboard Entry", "安全键盘输入"),
        LINK_HINT => (platform_text!("⌘+클릭하여 열기", "Ctrl+클릭하여 열기"), platform_text!("⌘+click to open", "Ctrl+click to open"), platform_text!("按住 ⌘ 单击打开", "按住 Ctrl 单击打开")),
        LINK_COPY => ("링크 복사", "Copy link", "复制链接"),
        LINK_OPEN => ("브라우저에서 열기", "Open in browser", "在浏览器中打开"),
        PASTE_CONFIRM => ("붙여넣기", "Paste", "粘贴"),
        PASTE_CANCEL => ("취소", "Cancel", "取消"),
        FILE_PASTE_FAILED => ("파일 경로를 붙여넣지 못했습니다. 터미널의 셸과 경로를 확인하고 다시 시도하세요.", "Could not paste the file path. Check the terminal shell and path, then try again.", "无法粘贴文件路径。请检查终端 Shell 和路径，然后重试。"),
        REMOTE_SENDING => ("전송 중…", "Sending…", "正在发送…"),
        REMOTE_SENDING_COUNT => ("전송 중 ({count})…", "Sending ({count})…", "正在发送（{count}）…"),
        REMOTE_SENDING_TIP => ("원격 호스트로 파일·이미지를 전송하고 있습니다.", "Sending pasted or dropped file to the remote host.", "正在向远程主机发送粘贴或拖入的文件。"),
        PASTE_WARNING => ("⚠ 여러 줄 붙여넣기 경고 ({lines}줄): 이 프로그램은 bracketed paste를 쓰지 않아 줄바꿈이 바로 실행될 수 있습니다 — {preview}", "⚠ Multiline paste warning ({lines} lines): this program does not use bracketed paste, so newlines may execute immediately — {preview}", "⚠ 多行粘贴警告（{lines} 行）：此程序未使用括号粘贴模式，因此换行可能立即执行 — {preview}"),
    }
    crash {
        TITLE => ("Krill이 지난번에 비정상 종료됐습니다", "Krill quit unexpectedly last time", "Krill 上次未正常退出"),
        BUNDLE => ("진단 번들 만들기", "Create diagnostic bundle", "创建诊断包"),
        DISMISS => ("닫기", "Close", "关闭"),
        BUNDLE_FAILED => ("진단 번들을 만들지 못했습니다", "Could not create the diagnostic bundle", "无法创建诊断包"),
        BUNDLE_FAILED_DETAIL => ("{error}\n크래시 로그는 남겨 두었고 다음 실행 때 다시 묻습니다.", "{error}\nThe crash logs were kept and you will be asked again next launch.", "{error}\n崩溃日志已保留，下次启动时会再次询问。"),
        DETAIL => ("크래시 로그 {n}개가 남아 있습니다. 진단 번들은 API 키·토큰·PEM·사용자명을 가린 텍스트 파일이며 자동으로 보내지 않습니다.", "{n} crash logs remain. The diagnostic bundle is a text file with API keys, tokens, PEM data, and usernames redacted. It is never sent automatically.", "剩余 {n} 份崩溃日志。诊断包是一个文本文件，其中已隐去 API 密钥、令牌、PEM 数据和用户名。它绝不会自动发送。"),
    }
    sidebar {
        TITLE => ("워크트리", "Worktrees", "工作树"),
        NEEDS_YOU => ("확인 필요", "Needs You", "需要你"),
        EMPTY => ("열린 프로젝트 없음", "No projects open", "没有打开的项目"),
        EMPTY_HINT => ("폴더나 git 저장소를 열면 프로젝트 > 워크트리 > 세션으로 정리됩니다.", "Open a folder or Git repository to see projects, worktrees, and sessions here.", "打开文件夹或 Git 仓库，即可在此查看项目、工作树和会话。"),
        PROJECTS => ("프로젝트", "Projects", "项目"),
        FOLDER => ("폴더", "Folder", "文件夹"),
        REFRESH => ("새로고침", "Refresh", "刷新"),
        PIN => ("핀 고정 / 해제", "Pin / Unpin", "固定 / 取消固定"),
        RENAME => ("이름 변경", "Rename", "重命名"),
        SAVE => ("저장", "Save", "保存"),
        CANCEL => ("취소", "Cancel", "取消"),
        SESSIONS => ("세션", "Session", "会话"),
        SESSION_COUNT => ("세션 {n}개", "{n} sessions", "{n} 个会话"),
        SESSION => ("세션", "Session", "会话"),
        LOOSE_SESSIONS => ("작업 폴더 미확인 세션", "Sessions without a folder", "未关联文件夹的会话"),
        LOOSE_SESSIONS_HINT => (
            "작업 폴더를 알 수 없어 프로젝트 아래에 넣지 못한 세션입니다(셸이 현재 폴더를 알리지 않는 경우 등).",
            "Sessions whose working folder is unknown, so they cannot be placed under a project (for example, the shell does not report its folder)."
        ,
            "工作目录未知、无法归入项目的会话（例如 shell 未报告其目录）。"),
        NEW_TERMINAL => ("여기서 새 터미널", "New terminal here", "在此新建终端"),
        OPEN_SESSION => ("세션 열기", "Open session", "打开会话"),
        CONTINUE_SESSION => ("새 세션에 이어하기…", "Continue in new session…", "在新会话中继续…"),
        CLOSE_SESSION => ("세션 종료…", "End session…", "结束会话…"),
        NEW_WORKTREE => ("새 워크트리", "New worktree", "新建工作树"),
        REPOSITORY => ("저장소", "Repository", "仓库"),
        DIRTY_COUNT => ("미커밋 {n}개", "{n} uncommitted", "{n} 项未提交更改"),
        OPEN_IN => ("{app}에서 열기", "Open in {app}", "在 {app} 中打开"),
        FOLD => ("접기", "Collapse", "收起"),
        UNFOLD => ("펼치기", "Expand", "展开"),
        STATE_0 => ("작업 중", "Working", "工作中"),
        STATE_1 => ("입력 대기", "Waiting for input", "等待输入"),
        STATE_2 => ("승인 대기", "Waiting for approval", "等待批准"),
        STATE_3 => ("완료", "Done", "完成"),
        STATE_4 => ("종료", "Exited", "已退出"),
        STATE_5 => ("알 수 없음", "Unknown", "未知"),
        UNREAD => ("미확인", "Unread", "未读"),
        HOST_LOCAL => ("내 Mac", "My Mac", "我的 Mac"),
        HOST_CONNECTED => ("연결됨", "Connected", "已连接"),
        HOST_CONNECTING => ("연결 중", "Connecting", "连接中"),
        HOST_DISCONNECTED => ("끊김", "Disconnected", "已断开连接"),
        HOST_NEEDS_LOGIN => ("로그인 필요 (인증 실패)", "Needs login (auth failed)", "需要登录（身份验证失败）"),
        HOST_RECONNECTING => ("다시 연결하는 중", "Reconnecting", "正在重新连接"),
        HOST_RECONNECT => ("다시 연결", "Reconnect", "重新连接"),
        HOST_REASON_OFFLINE => ("꺼져 있음", "Offline", "离线"),
        HOST_REASON_AUTH => ("인증 거부", "Auth rejected", "身份验证被拒绝"),
        HOST_REASON_REFUSED => ("원격 로그인 꺼짐", "Remote Login off", "远程登录已关闭"),
        HOST_REASON_NO_KRILL => ("Krill 없음", "Krill not running", "Krill 未运行"),
        DAEMON_SLOW => (
            "Krill 데몬 응답이 늦어 다시 시도하는 중입니다",
            "The Krill daemon is slow to respond. Retrying…"
        ,
            "Krill 守护进程响应缓慢。正在重试…"),
        SESSION_ACCOUNT_SWITCH => ("세션 계정 변경", "Change session account", "更改会话账户"),
        SESSION_ACCOUNT_CANCEL => ("계정 전환 취소", "Cancel account switch", "取消账户切换"),
        SESSION_ACCOUNT => ("계정 {label}", "Account {label}", "账户 {label}"),
        INFERRED_STATUS_TOOLTIP => ("터미널 제목이나 화면에서 추정한 상태입니다. 실제 상태와 다를 수 있습니다.", "Status inferred from the terminal title or screen. It may differ from the actual state.", "状态根据终端标题或画面推断，可能与实际状态不同。"),
        COORD_BADGE => ("지휘자", "coord", "协调者"),
        SEARCH_SHORT => ("검색", "Search", "搜索"),
        NAV_AGENT_DASHBOARD => ("에이전트 대시보드", "Agent Dashboard", "智能体仪表盘"),
        NAV_AUTOMATIONS => ("자동화", "Automations", "自动化"),
        NAV_BOTS => ("봇", "Bots", "机器人"),
        NAV_BOTS_ATTENTION => ("확인 필요 {n}건", "{n} needing attention", "{n} 个需要处理"),
        NEW_BOT => ("새 봇", "New bot", "新建机器人"),
        HIDE_FROM_SIDEBAR => ("사이드바에서 숨기기", "Hide from sidebar", "从侧边栏隐藏"),
        NAV_MOBILE => ("Krill 모바일", "Krill Mobile", "Krill 移动端"),
        SIDEBAR_SCOPE_ALL => ("전체", "All", "全部"),
        SIDEBAR_SCOPE_PROJECTS => ("프로젝트", "Projects", "项目"),
        SIDEBAR_SCOPE_TOOLS => ("봇 · 도구", "Bots & Tools", "机器人与工具"),
        HIDING_DISCOVERED_ONE => ("감지된 워크트리 1개 숨김", "Hiding 1 discovered worktree", "正在隐藏 1 个已发现的工作树"),
        HIDING_DISCOVERED => ("감지된 워크트리 {n}개 숨김", "Hiding {n} discovered worktrees", "正在隐藏 {n} 个已发现的工作树"),
        SHOWING_DISCOVERED_ONE => ("감지된 워크트리 1개 표시 중", "Showing 1 discovered worktree", "正在显示 1 个已发现的工作树"),
        SHOWING_DISCOVERED => ("감지된 워크트리 {n}개 표시 중", "Showing {n} discovered worktrees", "正在显示 {n} 个已发现的工作树"),
        REVEAL_ACTIVE => ("활성 워크트리로 이동", "Reveal active worktree", "显示活动工作树"),
        WORKSPACE_OPTIONS => ("워크스페이스 옵션", "Workspace options", "工作区选项"),
        WORKSPACE_OPTIONS_ACTIVE => ("워크스페이스 옵션(필터 {n}개)", "Workspace options ({n} filters)", "工作区选项（{n} 个筛选器）"),
        SHOW_SECTION => ("표시", "Show", "显示"),
        HOSTS_ROW => ("호스트", "Hosts", "主机"),
        ALL_HOSTS => ("모든 호스트", "All hosts", "所有主机"),
        ALL_HOSTS_DETAIL => ("모든 호스트 표시", "Show every host", "显示所有主机"),
        HOSTS_SELECTED_COUNT => ("호스트 {n}개", "{n} hosts", "{n} 台主机"),
        ALL_PROJECTS => ("모든 프로젝트", "All projects", "所有项目"),
        PROJECTS_SELECTED_COUNT => ("프로젝트 {n}개", "{n} projects", "{n} 个项目"),
        PROJECT_SEARCH_PLACEHOLDER => ("프로젝트 검색…", "Search projects…", "搜索项目..."),
        PROJECT_SEARCH_CLEAR => ("검색어 지우기", "Clear search", "清除搜索"),
        NO_MATCHING_PROJECTS => ("일치하는 프로젝트 없음", "No matching projects", "没有匹配的项目"),
        SELECT_ALL => ("모두 선택", "Select all", "选择全部"),
        CLEAR_SELECTION => ("지우기", "Clear", "清除"),
        GROUP_BY => ("그룹화 기준", "Group by", "分组依据"),
        GROUP_BY_SHORT_NONE => ("없음", "None", "无"),
        GROUP_BY_SHORT_STATUS => ("상태", "Status", "状态"),
        GROUP_BY_SHORT_REPO => ("프로젝트", "Project", "项目"),
        SORT_BY => ("정렬 기준", "Sort by", "排序方式"),
        SORT_BY_SMART => ("스마트 정렬", "Smart sort", "智能排序"),
        SORT_BY_RECENT => ("최근 활동순", "Recent activity", "最近活动"),
        SORT_BY_NAME => ("이름순", "Name", "名称"),
        SORT_BY_CREATED => ("수동", "Manual", "手动"),
        SORT_BY_SHORT_SMART => ("스마트", "Smart", "智能"),
        SORT_BY_SHORT_RECENT => ("최근", "Recent", "最近"),
        SORT_BY_SHORT_NAME => ("이름", "Name", "名称"),
        SORT_BY_SHORT_CREATED => ("수동", "Manual", "手动"),
        FILTERS => ("필터", "Filters", "筛选条件"),
        FILTER_HIDE_SLEEPING => ("유휴/수면 워크트리 숨기기", "Hide sleeping worktrees", "隐藏休眠的工作树"),
        FILTER_ALWAYS_SHOW_DEFAULT => ("기본 브랜치는 항상 표시", "Always show default branch", "始终显示默认分支"),
        FILTER_HIDE_AUTOMATION => ("자동화 워크트리 숨기기", "Hide automation worktrees", "隐藏自动化工作树"),
        FILTER_HIDE_CLI => ("CLI 생성 워크트리 숨기기", "Hide CLI worktrees", "隐藏 CLI 工作树"),
        FOLLOW_SESSION => ("열린 세션으로 자동 스크롤", "Scroll to the open session", "滚动到打开的会话"),
        FILTER_RESET => ("필터 초기화", "Reset filters", "重置筛选条件"),
        CARD_LAYOUT => ("카드 레이아웃", "Card layout", "卡片布局"),
        CARD_LAYOUT_DETAILED => ("상세 카드 (2~3줄)", "Detailed (2–3 lines)", "详细（2–3 行）"),
        CARD_LAYOUT_COMPACT => ("압축 카드 (1줄)", "Compact (1 line)", "紧凑（1 行）"),
        CARD_LAYOUT_SHORT_DETAILED => ("상세", "Detailed", "详细"),
        CARD_LAYOUT_SHORT_COMPACT => ("콤팩트", "Compact", "紧凑"),
        CARD_PROPERTIES => ("속성 표시", "Show properties", "显示属性"),
        SHOW_PROPERTIES_HOVER => ("호버", "Hover", "悬停"),
        COMPACT_HOVER_HINT => ("콤팩트 모드에서는 호버 시 표시", "Shown on hover in compact mode", "紧凑模式下悬停时显示"),
        PROP_ISSUE => ("이슈 배지", "Issue badge", "议题徽标"),
        PROP_COMMENT => ("코멘트 줄", "Comment line", "评论行"),
        PROP_PORTS => ("리스닝 포트 배지", "Listening ports", "监听端口"),
        PROP_BRANCH => ("브랜치명 부제", "Branch subtitle", "分支副标题"),
        PROP_HOST => ("호스트 배지", "Host badge", "主机徽标"),
        STATUS_TODO => ("할 일", "Todo", "待办"),
        STATUS_IN_PROGRESS => ("진행 중", "In Progress", "进行中"),
        STATUS_IN_REVIEW => ("검토 중", "In Review", "审核中"),
        STATUS_COMPLETED => ("완료", "Completed", "已完成"),
        CREATE_CHILD_WORKTREE => ("자식 워크트리 만들기…", "Create Child Worktree…", "创建子工作树…"),
        SET_PARENT_WORKSPACE => ("부모 워크트리 설정…", "Set Parent Workspace…", "设置父工作区…"),
        REMOVE_PARENT => ("부모 연결 해제", "Remove Parent", "移除父级"),
        SLEEP_WORKTREE => ("워크트리 수면 전환", "Sleep", "休眠"),
        WAKE_WORKTREE => ("워크트리 깨우기", "Wake", "唤醒"),
        SLEEP_WITH_DESCENDANTS => ("자손 포함 수면 전환 ({n})", "Sleep with Descendants ({n})", "连同子工作树休眠（{n}）"),
        DELETE_WORKTREE => ("워크트리 삭제", "Delete", "删除"),
        DELETE_WITH_DESCENDANTS => ("자손 포함 삭제 ({n})", "Delete with Descendants ({n})", "连同子工作树删除（{n}）"),
        DELETE_TITLE => ("워크트리 삭제", "Delete worktree", "删除工作树"),
        DELETE_DESC => ("'{name}'을(를) 삭제합니다. 이 작업은 되돌릴 수 없습니다.", "Delete '{name}'? This cannot be undone.", "要删除“{name}”吗？此操作无法撤销。"),
        DELETE_DESC_WITH_DESCENDANTS => ("'{name}'과(와) 자손 워크트리 {n}개를 삭제합니다. 이 작업은 되돌릴 수 없습니다.", "Delete '{name}' and {n} descendant worktrees? This cannot be undone.", "要删除“{name}”及其 {n} 个子工作树吗？此操作无法撤销。"),
        DELETE_DIRTY => ("미커밋 변경 {n}개가 있습니다.", "{n} uncommitted changes.", "{n} 项未提交的更改。"),
        DELETE_FORCE => ("미커밋 변경도 함께 삭제합니다 (강제 삭제)", "Also delete uncommitted changes (force)", "同时删除未提交的更改（强制）"),
        DELETE_CONFIRM => ("삭제", "Delete", "删除"),
        CHILD_COUNT => ("{n} 하위", "{n} children", "{n} 个子项"),
        FOLD_CHILDREN => ("자식 워크트리 {n}개 접기", "Collapse {n} children", "折叠 {n} 个子项"),
        UNFOLD_CHILDREN => ("자식 워크트리 {n}개 펼치기", "Expand {n} children", "展开 {n} 个子项"),
        PINNED_GROUP => ("고정됨", "Pinned", "已固定"),
        COPY_PATH => ("경로 복사", "Copy Path", "复制路径"),
        COPY_NAME => ("이름 복사", "Copy Name", "复制名称"),
        MARK_READ => ("읽음으로 표시", "Mark as Read", "标记为已读"),
        PROJECT_SETTINGS => ("프로젝트 설정…", "Project Settings…", "项目设置…"),
        REMOVE_PROJECT => ("프로젝트 제거", "Remove Project", "删除项目"),
        REMOVE_PROJECT_CONFIRM => ("사이드바에서 프로젝트를 제거할까요? 파일과 실행 중인 세션은 유지됩니다.", "Remove this project from the sidebar? Files and running sessions are kept.", "要从侧边栏移除此项目吗？文件和正在运行的会话会保留。"),
        LAST_PROMPT_LABEL => ("마지막 프롬프트", "Last prompt", "上次提示词"),
        PREV_PROMPT_PREFIX => ("이전", "Prev", "上一条"),
        PROMPT_HISTORY_BTN => ("히스토리", "History", "历史记录"),
        PROMPT_COPY_BTN => ("복사", "Copy", "复制"),
        PROMPT_COPIED => ("프롬프트 복사됨", "Prompt copied", "提示词已复制"),
        PROMPT_TIMELINE_TITLE => ("최근 프롬프트 히스토리", "Recent Prompt History", "最近的提示词历史记录"),
        TURN_BADGE => ("턴 {n}", "Turn {n}", "回合 {n}"),
        REPO_LOAD_LOADING_ARIA => ("Git 상태 확인 중", "Loading git status", "正在加载 Git 状态"),
        REPO_LOAD_TIMED_OUT_ARIA => ("Git 상태 응답 지연", "Git status timed out", "Git 状态加载超时"),
        REPO_LOAD_CHECKING_TIP => ("Git 상태 확인 중", "Checking git status", "正在检查 Git 状态"),
        REPO_LOAD_SLOW_LABEL => ("지연", "Slow", "缓慢"),
        REPO_LOAD_SLOW_TIP => ("이 저장소의 Git 상태 응답이 지연되고 있습니다 (다른 저장소는 정상 표시)", "Git status timed out for this repository (other repositories remain unaffected)", "此仓库的 Git 状态加载超时（其他仓库不受影响）"),
    }
    link {
        RECONNECTING => ("세션 데몬에 다시 연결하는 중… 세션은 krill-holder가 보관하고 있습니다", "Reconnecting to the session daemon… krill-holder is keeping your sessions", "正在重新连接到会话守护进程…krill-holder 正在保留你的会话"),
        FAILED => ("세션 데몬에 연결하지 못했습니다", "Could not connect to the session daemon", "无法连接到会话守护进程"),
        RETRYING => ("다시 시도하는 중", "Retrying", "正在重试"),
        JOB_RESTRICTED => ("작업 스케줄러 같은 제한된 환경에서 실행돼 세션 데몬을 띄울 수 없습니다. 시작 메뉴나 시작프로그램 폴더에서 Krill을 실행하세요", "Krill was started in a restricted environment such as Task Scheduler and cannot start the session daemon. Start Krill from the Start menu or the Startup folder", "Krill 在任务计划程序等受限环境中启动，无法启动会话守护进程。请从开始菜单或启动文件夹启动 Krill"),
        UNCERTAIN => ("전달됐는지 알 수 없는 입력(다시 보내지 않음)", "Input delivery uncertain (not resent)", "输入投递状态不确定（未重新发送）"),
        EXPIRED => ("5분이 지나 보내지 않은 입력", "Input not sent after five minutes", "输入超过五分钟仍未发送"),
        NEW_SESSION => ("새 셸이라 보내지 않은 입력", "Input not sent to the new shell", "输入未发送到新的 shell"),
        SESSION_CLOSED => ("세션이 끝나 보내지 않은 입력", "Input not sent because the session ended", "由于会话已结束，输入未发送"),
        FULL => ("보류 한도를 넘어 보내지 않은 입력", "Input not sent because the queue is full", "由于队列已满，输入未发送"),
        UNSUPPORTED => ("데몬이 입력 프로토콜을 지원하지 않아 보내지 않은 입력", "Input not sent because the daemon does not support the input protocol", "由于守护进程不支持该输入协议，输入未发送"),
        ACCOUNT_SWITCH_FAILED => ("계정 전환이 실패해 보내지 않은 입력", "Input not sent because the account switch failed", "由于账户切换失败，输入未发送"),
        STALLED => ("칸의 응답이 멈췄습니다 — 데몬이 멈췄을 수 있습니다", "Pane is not responding — the daemon may have stalled", "窗格无响应——守护进程可能已停滞"),
        HISTORY_LIMIT => ("기록 캐시 한도에 도달했습니다. 현재 화면은 유지되며, 맨 아래로 돌아가면 새 기록 보기를 엽니다.", "History cache metadata limit reached. Current view is retained; return to the bottom to open a new view.", "已达到历史缓存元数据上限。当前视图会保留；返回到最底部即可打开新视图。"),
        HISTORY_MISSING => ("원본 기록을 더 이상 불러올 수 없습니다. 현재 화면은 유지되며, 맨 아래로 돌아가면 새로고침됩니다.", "Original history is no longer available. Current view is retained; return to the bottom to refresh.", "原始历史记录已不可用。当前视图会保留；返回到最底部即可刷新。"),
        HISTORY_EXPIRED => ("기록 보기가 변경되었거나 만료되었습니다. 현재 화면은 유지되며, 맨 아래로 돌아가면 새로고침됩니다.", "History view changed or expired. Current view is retained; return to the bottom to refresh.", "历史视图已更改或过期。当前视图会保留；返回到最底部即可刷新。"),
    }
    menu_bar {
        OPEN => ("창 열기", "Open window", "打开窗口"),
        QUIT => ("완전 종료", "Quit Krill", "退出 Krill"),
        DISCONNECTED => ("Krill · 연결 끊김", "Krill · Disconnected", "Krill · 已断开连接"),
        WORKING => ("작업 중", "Working", "工作中"),
        WAITING => ("대기", "Waiting", "等待中"),
    }
    alert {
        SESSION_NUMBER => ("세션 #{id}", "Session #{id}", "会话 #{id}"),
        WAITING => ("입력 대기", "Waiting for input", "等待输入"),
        BLOCKED => ("권한 승인 대기", "Waiting for permission", "等待权限"),
        DONE => ("작업 완료", "Work completed", "工作已完成"),
        WAITING_BODY => ("에이전트가 입력을 기다리고 있습니다.", "The agent is waiting for input.", "智能体正在等待输入。"),
        BLOCKED_BODY => ("에이전트가 권한 승인을 기다리고 있습니다.", "The agent is waiting for permission approval.", "智能体正在等待权限审批。"),
        DONE_BODY => ("에이전트 작업이 완료되었습니다.", "The agent has completed its work.", "智能体已完成工作。"),
        BELL => ("터미널 벨", "Terminal bell", "终端响铃"),
        BELL_BODY => ("터미널에서 벨이 울렸습니다.", "The terminal rang the bell.", "终端响铃。"),
    }
    add_project {
        TITLE => ("프로젝트 추가", "Add a project", "添加项目"),
        BROWSE => ("폴더 찾아보기", "Browse folder", "浏览文件夹"),
        BROWSE_DESC => ("로컬 폴더나 Git 레포를 새 탭으로 엽니다", "Open a local folder or Git repo in a new tab", "在新标签页中打开本地文件夹或 Git 仓库"),
        OTHER => ("다른 추가 방법", "Other ways to add", "其他添加方式"),
        CLONE => ("URL에서 복제", "Clone from URL", "从 URL 克隆"),
        CLONE_DESC => ("원격 Git 레포를 복제합니다", "Clone a remote Git repo", "克隆远程 Git 仓库"),
        CREATE => ("새 프로젝트 만들기", "Create a new project", "创建新项目"),
        CREATE_DESC => ("빈 폴더에서 시작합니다(git init)", "Start from an empty folder (git init)", "从空文件夹开始（git init）"),
        URL => ("Git URL", "Git URL", "git 网址"),
        URL_PLACEHOLDER => ("https://github.com/owner/repo.git", "https://github.com/owner/repo.git", "https://github.com/owner/repo.git"),
        BAD_URL => ("레포 URL을 입력하세요", "Enter a repository URL", "请输入仓库 URL"),
        BACK => ("뒤로", "Back", "返回"),
        CLONE_SUBMIT => ("위치 선택 후 복제", "Choose location and clone", "选择位置并克隆"),
        CLONE_LOCATION => ("복제할 위치", "Clone into", "克隆到"),
        LOCATION => ("실행 위치", "Execution location", "运行位置"),
        REMOTE_PATH => ("호스트 경로", "Path on host", "主机上的路径"),
        REMOTE_PATH_PLACEHOLDER => ("/home/user/project", "/home/user/project", "/home/user/project"),
        REMOTE_PATH_BAD => ("호스트의 절대 경로를 입력하세요", "Enter an absolute path on the host", "请输入主机上的绝对路径"),
        REMOTE_DEST => ("호스트에 복제할 폴더", "Destination folder on host", "主机上的目标文件夹"),
        OPEN_SUBMIT => ("열기", "Open", "打开"),
        CREATE_SUBMIT => ("만들기", "Create", "创建"),
        CLONE_SUBMIT_REMOTE => ("복제", "Clone", "克隆"),
        CLOSE => ("닫기", "Close", "关闭"),
        SERVER_BROWSE_TITLE => ("서버 파일 시스템 찾아보기", "Browse server filesystem", "浏览服务器文件系统"),
        SERVER_BROWSE_SUBTITLE => ("디렉터리로 이동한 후 선택을 클릭하여 선택합니다.", "Navigate to a directory, then click Select.", "导航到目录，然后点击“选择”。"),
        SERVER_BROWSE_FILTER_PLACEHOLDER => ("필터링하려면 입력하거나 경로를 입력하세요...", "Type to filter or enter a path...", "键入要搜索的内容或输入路径..."),
        SERVER_BROWSE_UP => ("상위 폴더로 이동", "Go to parent directory", "转到上一级目录"),
        SERVER_BROWSE_HOME => ("홈 폴더로 이동", "Go to home directory", "转到主目录"),
        SERVER_BROWSE_LOADING => ("폴더 목록을 불러오는 중…", "Loading directory…", "正在加载目录…"),
        SERVER_BROWSE_EMPTY => ("하위 폴더가 없습니다", "No subdirectories", "没有子目录"),
        SERVER_BROWSE_NO_MATCH => ("일치하는 폴더가 없습니다", "No matching folders", "没有匹配的文件夹"),
        SERVER_BROWSE_FOOTER_OPEN => ("이 호스트에서 프로젝트로 열립니다 · {path}", "Opens as a project on this host · {path}", "将在此主机上作为项目打开 · {path}"),
        SERVER_BROWSE_FOOTER_CLONE => ("이 호스트의 선택 폴더에 복제합니다 · {path}", "Clones into this folder on this host · {path}", "将克隆到此主机上的这个文件夹 · {path}"),
        SERVER_BROWSE_SELECT => ("폴더 선택", "Select folder", "选择文件夹"),
        SERVER_BROWSE_CANCEL => ("취소", "Cancel", "取消"),
        SERVER_BROWSE_BROWSE_BTN => ("찾아보기", "Browse", "浏览"),
        SERVER_BROWSE_UNAVAILABLE => ("원격 탐색기를 사용할 수 없습니다. 경로를 직접 입력해 열 수 있습니다.", "Remote browser is unavailable. You can still type a path directly.", "远程浏览器不可用。你仍可直接输入路径。"),
    }
    continue_session {
        TITLE => ("새 세션에 이어하기", "Continue in new session", "在新会话中继续"),
        SUBTITLE => ("현재 세션(s{id})의 최근 터미널 맥락을 새 에이전트 탭으로 전달합니다.", "Pass recent terminal context from session s{id} to a new agent tab.", "将会话 s{id} 最近的终端上下文传递到新的智能体标签页。"),
        TARGET_AGENT => ("대상 에이전트", "Target agent", "目标智能体"),
        PROMPT_LABEL => ("추가 지시사항", "Additional instructions", "附加指令"),
        OPTIONAL => ("[선택]", "[Optional]", "[可选]"),
        PROMPT_PLACEHOLDER => ("새 세션에서 이어서 할 작업을 입력하세요 (비우면 기본 이어하기 지시 전송)", "Instructions for the new session (leave blank for default handoff prompt)", "为新会话输入指令（留空则使用默认交接提示词）"),
        CANCEL => ("취소", "Cancel", "取消"),
        SUBMIT => ("새 세션 시작", "Start new session", "开始新会话"),
        CLOSE => ("닫기", "Close", "关闭"),
    }
    worktree {
        TITLE => ("워크트리 만들기", "Create worktree", "创建工作树"),
        HOST_LABEL => ("실행 위치", "Run on", "运行于"),
        HOST_SEARCH => ("호스트 검색…", "Search hosts…", "搜索主机…"),
        REPO_LABEL => ("프로젝트", "Project", "项目"),
        PROJECT_PLACEHOLDER => ("프로젝트 선택", "Choose project", "选择项目"),
        PROJECT_SEARCH => ("프로젝트 검색…", "Search projects…", "搜索项目..."),
        NAME_LABEL => ("이름", "Name", "名称"),
        BASE_LABEL => ("시작 브랜치", "Branch from", "分支来自"),
        SEARCH_BRANCHES => ("브랜치 검색…", "Search branches…", "搜索分支…"),
        DEFAULT_BRANCH => ("기본 브랜치", "Default branch", "默认分支"),
        BRANCHES_UNAVAILABLE => ("브랜치 목록을 불러오지 못했습니다. 고급 옵션에서 ref를 직접 지정할 수 있습니다.", "Could not load branches. Enter a ref in Advanced options.", "无法加载分支。请在高级选项中输入 ref。"),
        NO_BRANCHES => ("일치하는 브랜치가 없습니다", "No branches found", "未找到分支"),
        CUSTOM_REF => ("직접 ref 지정", "Custom ref", "自定义 ref"),
        ADVANCED => ("고급 옵션", "Advanced", "高级"),
        OPTIONAL => ("[선택]", "[Optional]", "[可选]"),
        NAME => ("워크트리 이름 (비우면 자동 생성)", "Worktree name (blank to generate)", "工作树名称（留空则自动生成）"),
        BASE => ("비우면 기본 브랜치", "Blank for default branch", "留空则使用默认分支"),
        FOLDER_NOTICE => ("git 저장소가 아닌 폴더라 별도 워크트리(복사본·브랜치)를 만들 수 없습니다. 만들기를 누르면 이 폴더를 그대로 열고, 고른 에이전트도 이 폴더에서 시작합니다.", "This folder is not a git repository, so no separate worktree (copy or branch) can be created. Create opens this folder as-is and starts any selected agents here.", "此文件夹不是 Git 仓库，因此无法创建单独的工作树（副本或分支）。“创建”会按原样打开此文件夹，并在此处启动所选智能体。"),
        CREATE => ("만들기", "Create", "创建"),
        CLOSE => ("닫기", "Close", "关闭"),
        CREATING => ("생성 중… 큰 레포는 수 초 걸릴 수 있습니다", "Creating… Large repositories may take a few seconds", "正在创建…大型仓库可能需要几秒钟"),
        CREATING_ROW => ("워크트리 생성 중…", "Creating worktree…", "正在创建工作树…"),
        NAME_TOO_LONG => ("이름은 UTF-8 255바이트 이하여야 합니다.", "Name must be at most 255 UTF-8 bytes.", "名称不得超过 255 个 UTF-8 字节。"),
        UNSUPPORTED => ("데몬이 워크트리 생성을 지원하지 않습니다. 데몬을 업데이트하세요", "The daemon does not support worktree creation. Update the daemon.", "守护进程不支持创建工作树。请更新守护进程。"),
        UNEXPECTED => ("데몬이 예상하지 못한 응답을 보냈습니다", "The daemon sent an unexpected response", "守护进程返回了意外响应"),
        UNTRUSTED => ("이 레포의 setup 스크립트를 아직 승인하지 않았습니다. 내용을 확인하세요.", "This repository’s setup script has not been approved. Review its contents.", "此仓库的设置脚本尚未获批准。请查看其内容。"),
        APPROVE => ("승인하고 실행", "Approve and run", "批准并运行"),
        SKIP => ("setup 건너뛰기", "Skip setup", "跳过设置"),
        PREPARING => ("사전 준비 중… (최대 512 MiB, 5분 뒤 정리)", "Preparing… (up to 512 MiB, cleaned up after 5 min)", "正在准备…（最多 512 MiB，5 分钟后清理）"),
        PREPARED => ("사전 준비 완료", "Prepared", "准备完成"),
        CANCEL_PREPARATION => ("사전 준비 취소", "Cancel preparation", "取消准备"),
        CREATED => ("만들었습니다", "Created", "创建时间"),
        SETUP => ("setup 세션", "Setup session", "设置会话"),
        SYMLINKS_PREVIEW => ("공유 심볼릭 링크: {paths}", "Shared symlinks: {paths}", "共享符号链接：{paths}"),
        SETUP_PREVIEW => ("자동 setup 훅: {script}", "Setup hook: {script}", "设置钩子：{script}"),
        ARCHIVE_PREVIEW => ("삭제 전 archive 훅: {script}", "Archive hook: {script}", "归档钩子：{script}"),
        PROMPT_TITLE => ("Setup 스크립트 감지됨 ({source})", "Setup script detected ({source})", "检测到设置脚本（{source}）"),
        PROMPT_DESC => ("새 워크트리 생성 시 자동으로 실행할까요?", "Run automatically when creating new worktrees?", "创建新工作树时自动运行？"),
        PROMPT_ENABLE => ("승인 및 저장", "Approve & Save", "批准并保存"),
        PROMPT_DISMISS => ("숨기기", "Dismiss", "关闭"),
        PROMPT_SETTINGS => ("설정 열기", "Open Settings", "打开设置"),
        PARENT_LABEL => ("부모 워크트리", "Parent worktree", "父工作树"),
        AGENTS_LABEL => ("에이전트 실행 (복수 선택 시 Fan-Out)", "Launch agents (multi-select for Fan-Out)", "启动智能体（多选以并行分派 Fan-Out）"),
        INITIAL_PROMPT_LABEL => ("초기 프롬프트", "Initial prompt", "初始提示词"),
        INITIAL_PROMPT_PLACEHOLDER => ("생성 직후 에이전트에 보낼 초기 지시문", "Initial instructions to send after creation", "创建后发送的初始指令"),
    }
    resources {
        TITLE => ("리소스", "Resources", "资源"),
        APP => ("앱", "App", "应用"),
        DAEMON => ("데몬", "Daemon", "守护进程"),
        DISK => ("디스크", "Disk", "磁盘"),
        TOTAL => ("합계", "Total", "总计"),
        SESSION => ("세션", "Session", "会话"),
        EXITED => ("종료됨", "Exited", "已退出"),
        KILL => ("×", "×", "×"),
        RESTART => ("데몬 재시작", "Restart daemon", "重新启动守护进程"),
        RESTART_TITLE => ("데몬을 재시작할까요?", "Restart the daemon?", "重启守护进程？"),
        RESTART_DETAIL => ("세션은 그대로 유지됩니다. 재시작하는 동안 화면이 잠깐 재연결됩니다.", "Sessions keep running. The screen briefly reconnects during restart.", "会话会继续运行。重启期间屏幕会短暂重新连接。"),
        RESTART_SENT => ("데몬 재시작을 요청했습니다", "Daemon restart requested", "已请求重启守护进程"),
        KILL_TITLE_NAMED => ("{name}을(를) 종료할까요?", "End {name}?", "结束 {name}？"),
        KILL_DETAIL => ("세션의 프로세스(에이전트 포함)를 끝냅니다. 되돌릴 수 없습니다.", "End the session’s processes, including its agent. This cannot be undone.", "结束后会终止此会话的进程（包括其智能体）。此操作无法撤销。"),
        KILL_CONFIRM => ("종료", "End session", "结束会话"),
        KILL_SENT => ("세션 종료를 요청했습니다", "Session termination requested", "已请求结束会话"),
        CANCEL => ("취소", "Cancel", "取消"),
        FAILED => ("측정 실패", "Measurement failed", "测量失败"),
        OUTDATED => ("데몬 업데이트 필요", "Daemon update required", "需要更新守护进程"),
    }
    diff {
        TITLE => ("변경 사항", "Changes", "更改"),
        FILES => ("파일", "Files", "文件"),
        FILES_TOOLTIP => (platform_text!("파일 탐색기 (⇧⌘E)", "파일 탐색기 (Ctrl+Alt+Shift+E)"), platform_text!("File Explorer (⇧⌘E)", "File Explorer (Ctrl+Alt+Shift+E)"), platform_text!("文件资源管理器（⇧⌘E）", "文件资源管理器（Ctrl+Alt+Shift+E）")),
        REFRESH => ("변경 파일 새로고침", "Refresh changed files", "刷新已更改的文件"),
        COLLAPSE => (platform_text!("오른쪽 패널 접기 (⌥⌘B)", "오른쪽 패널 접기 (Ctrl+Alt+B)"), platform_text!("Collapse right panel (⌥⌘B)", "Collapse right panel (Ctrl+Alt+B)"), platform_text!("折叠右侧面板（⌥⌘B）", "折叠右侧面板（Ctrl+Alt+B）")),
        WORKTREE => ("작업 트리", "Working tree", "工作树"),
        INDEX => ("스테이징", "Staged", "已暂存"),
        LOADING => ("변경 사항을 읽는 중…", "Loading changes…", "正在加载更改…"),
        EMPTY => ("변경 파일을 선택하세요", "Select a changed file", "选择已更改的文件"),
        BINARY => ("바이너리", "Binary", "二进制"),
        LIMITED => ("변경 목록이 상한에 도달했습니다", "Change list limit reached", "更改列表已达到上限"),
        OPEN_IN_EDITOR => ("에디터로 열기", "Open in Editor", "在编辑器中打开"),
        EXPLORER_FILTER => ("파일 이름 필터…", "Filter by file name…", "按文件名筛选…"),
        EXPLORER_NEW_FILE => ("새 파일", "New File", "新文件"),
        EXPLORER_NEW_FOLDER => ("새 폴더", "New Folder", "新建文件夹"),
        EXPLORER_DOTFILES => ("숨김 파일 표시 (.dotfiles)", "Show hidden files (.dotfiles)", "显示隐藏文件（.dotfiles）"),
        EXPLORER_IGNORED => ("Git 무시 파일 표시 (.gitignore)", "Show gitignored files (.gitignore)", "显示被 Git 忽略的文件（.gitignore）"),
        EXPLORER_COLLAPSE_ALL => ("폴더 모두 접기", "Collapse all folders", "折叠所有文件夹"),
        EXPLORER_RENAME => ("이름 변경", "Rename", "重命名"),
        EXPLORER_DELETE => ("휴지통으로 이동", "Move to Trash", "移到废纸篓"),
        EXPLORER_DELETE_FILE_TITLE => ("파일 '{name}'을(를) 휴지통으로 이동할까요?", "Move file '{name}' to Trash?", "将文件“{name}”移到废纸篓？"),
        EXPLORER_DELETE_FOLDER_TITLE => ("폴더 '{name}'을(를) 휴지통으로 이동할까요?", "Move folder '{name}' to Trash?", "将文件夹“{name}”移到废纸篓？"),
        EXPLORER_DELETE_FILE_DESC => ("파일이 운영체제 휴지통으로 이동됩니다.", "The file will be moved to the operating system Trash.", "文件将被移到操作系统的废纸篓。"),
        EXPLORER_DELETE_FOLDER_DESC => ("폴더와 하위 항목이 모두 운영체제 휴지통으로 이동됩니다.", "The folder and its contents will be moved to the operating system Trash.", "文件夹及其内容将被移到操作系统的废纸篓。"),
        EXPLORER_COPY_PATH => ("절대 경로 복사", "Copy Path", "复制路径"),
        EXPLORER_COPY_REL_PATH => ("상대 경로 복사", "Copy Relative Path", "复制相对路径"),
        EXPLORER_REVEAL_FINDER => (platform_text!("Finder에서 보기", "파일 탐색기에서 보기"), platform_text!("Reveal in Finder", "Show in File Explorer"), platform_text!("在访达中显示", "在文件资源管理器中显示")),
        EXPLORER_IGNORED_LABEL => ("git", "git", "git"),
        EXPLORER_CANCEL => ("취소", "Cancel", "取消"),
        EXPLORER_EMPTY => ("표시할 파일이 없습니다", "No files to show", "没有可显示的文件"),
        EXPLORER_FILTER_EMPTY => ("일치하는 파일이 없습니다", "No matching files", "没有匹配的文件"),
        EXPLORER_LOADING => ("파일 목록을 읽는 중…", "Loading files…", "正在加载文件..."),
        SEARCH => ("검색", "Search", "搜索"),
        SEARCH_TOOLTIP => (platform_text!("워크스페이스 검색 (⇧⌘F)", "워크스페이스 검색 (Ctrl+Alt+Shift+F)"), platform_text!("Search in Workspace (⇧⌘F)", "Search in Workspace (Ctrl+Alt+Shift+F)"), platform_text!("在工作区中搜索（⇧⌘F）", "在工作区中搜索（Ctrl+Alt+Shift+F）")),
        SEARCH_PLACEHOLDER => ("파일에서 검색…", "Search in files…", "在文件中搜索…"),
        SEARCH_CASE_LABEL => ("Aa", "Aa", "Aa"),
        SEARCH_WORD_LABEL => ("ab", "ab", "ab"),
        SEARCH_CASE_SENSITIVE => ("대소문자 구분", "Match Case", "区分大小写"),
        SEARCH_WHOLE_WORD => ("단어 단위 일치", "Match Whole Word", "匹配整个单词"),
        SEARCH_REGEX => ("정규식 사용", "Use Regular Expression", "使用正则表达式"),
        SEARCH_INCLUDE_LABEL => ("포함할 파일", "Include", "要包含的文件"),
        SEARCH_INCLUDE_PLACEHOLDER => ("예: *.ts, src/**", "e.g. *.ts, src/**", "例如 *.ts、src/**"),
        SEARCH_EXCLUDE_LABEL => ("제외할 파일", "Exclude", "排除"),
        SEARCH_EXCLUDE_PLACEHOLDER => ("예: *.test.ts, dist/**", "e.g. *.test.ts, dist/**", "例如 *.test.ts、dist/**"),
        SEARCH_SUMMARY => ("{files}개 파일에서 {matches}개 결과", "{matches} results in {files} files", "在 {files} 个文件中找到 {matches} 个结果"),
        SEARCH_TRUNCATED => ("{files}개 파일에서 {matches}+개 결과 (일부 생략)", "{matches}+ results in {files} files (results truncated)", "在 {files} 个文件中找到 {matches}+ 个结果（部分结果已截断）"),
        SEARCH_IDLE => ("검색어를 입력해 워크스페이스 파일을 검색하세요", "Type to search across files in this worktree", "输入内容以搜索此工作树中的文件"),
        SEARCH_LOADING => ("검색 중…", "Searching…", "正在搜索…"),
        SEARCH_NO_RESULTS => ("일치하는 결과가 없습니다", "No results found", "未找到结果"),
        SEARCH_REMOTE_UNSUPPORTED => ("원격 호스트 작업공간은 아직 검색할 수 없습니다", "Searching a remote host workspace is not supported yet", "尚不支持搜索远程主机工作区"),
        REMOTE_DISCONNECTED => ("원격 호스트에 연결되지 않았습니다. 연결되면 변경 사항을 불러옵니다", "Not connected to the remote host. Changes load once it connects", "未连接到远程主机。连接后会加载更改"),
        SEARCH_COPY_LINE_PATH => ("상대 경로:줄 복사", "Copy Path:Line", "复制路径:行号"),
        SEARCH_FILE_MORE_MATCHES => ("이 파일에 +{count}개 이상 일치 항목 생략", "+{count} more matches in this file", "此文件中还有 +{count} 个匹配项"),
        SEARCH_FILE_MORE_MATCHES_SINGLE => ("이 파일에 추가 일치 항목 더 있음", "More matches in this file", "此文件中还有更多匹配项"),
    }
    editor {
        QUICK_OPEN_FAILED => ("파일 목록을 불러오지 못했습니다", "Couldn't load the file list", "无法加载文件列表"),
        DELETED => ("디스크에서 지워진 파일입니다.", "The file was deleted on disk.", "文件已在磁盘上删除。"),
        OPEN_FAILED => ("파일을 열 수 없습니다: {error}", "Cannot open file: {error}", "无法打开文件：{error}"),
        TOO_LARGE => ("파일이 너무 커서 에디터로 열지 않습니다 ({size} MiB, 한도 {limit} MiB)", "File is too large for the editor ({size} MiB, limit {limit} MiB)", "文件过大，无法在编辑器中打开（{size} MiB，上限 {limit} MiB）"),
        BINARY => ("텍스트 파일이 아니라 에디터로 열 수 없습니다", "Not a text file; cannot open in the editor", "不是文本文件，无法在编辑器中打开"),
        NOT_UTF8 => ("UTF-8 텍스트가 아니라 에디터로 열 수 없습니다", "Not UTF-8 text; cannot open in the editor", "不是 UTF-8 文本，无法在编辑器中打开"),
        DIRECTORY => ("폴더는 에디터로 열 수 없습니다", "Folders cannot be opened in the editor", "无法在编辑器中打开文件夹"),
        NOT_FILE => ("일반 파일이 아니라(파이프·소켓·장치) 에디터로 열 수 없습니다", "Not a regular file (pipe, socket or device); cannot open in the editor", "不是常规文件（管道、套接字或设备），无法在编辑器中打开"),
        REMOTE_DISCONNECTED => ("원격 호스트에 연결되지 않았습니다. 연결되면 파일을 불러옵니다.", "Not connected to the remote host. The file loads once it connects.", "未连接到远程主机。连接后会加载文件。"),
        PREVIEW => ("미리보기", "Preview", "预览"),
        SOURCE => ("원본", "Source", "来源"),
        OPEN_BROWSER => ("브라우저로 열기", "Open in Browser", "在浏览器中打开"),
        OPEN_BROWSER_TOOLTIP => ("기본 웹 브라우저에서 이 HTML 파일을 엽니다", "Open this HTML file in your default web browser", "在默认网页浏览器中打开此 HTML 文件"),
        TABLE => ("표", "Table", "表格"),
        CELLS => ("셀", "Cells", "单元格"),
        IMAGE => ("이미지", "Image", "图片"),
    }
    search {
        CASE_LABEL => ("Aa", "Aa", "Aa"),
        REGEX_LABEL => (".*", ".*", ".*"),
        CASE_SENSITIVE => ("대소문자 구분", "Match Case", "区分大小写"),
        REGEX => ("정규식", "Regular Expression", "正则表达式"),
        INVALID_REGEX => ("올바르지 않은 정규식", "Invalid regular expression", "正则表达式无效"),
        PLACEHOLDER => (platform_text!("터미널 검색 (⌘F)", "터미널 검색 (Ctrl+Shift+F)"), platform_text!("Search terminal (⌘F)", "Search terminal (Ctrl+Shift+F)"), platform_text!("搜索终端（⌘F）", "搜索终端（Ctrl+Shift+F）")),
        PREV => ("이전 일치 (↑)", "Previous match (↑)", "上一个匹配项（↑）"),
        NEXT => ("다음 일치 (↓)", "Next match (↓)", "下一个匹配项（↓）"),
        CLOSE => ("검색 닫기 (Esc)", "Close search (Esc)", "关闭搜索（Esc）"),
        EMPTY => ("0건", "0 matches", "0 个匹配项"),
        INCOMPLETE => ("일부 검색", "Partial", "部分"),
        INCOMPLETE_HELP => ("일부 기록을 검색하지 못했습니다. 검색을 다시 실행할 수 있습니다.", "Some history could not be searched. You can run the search again.", "部分历史记录无法搜索。你可以重新运行搜索。"),
        STALE => ("오래됨", "Stale", "已过时"),
        WRAPPED => ("순환", "Wrapped", "已回绕"),
    }
    settings {
        KEYS_TEMPLATE => (
            platform_text!(
                "# 키 바인딩 재정의. 저장하면 바로 반영됩니다.\n# 값은 액션 이름(예: shell::NewTab, shell::SplitRight, shell::Jump, settings::ZoomIn).\n# 빈 문자열은 그 키의 기본 바인딩을 모두 끕니다. 한 액션의 기본 키만 끄려면 [disabled]에 적습니다.\n[bindings]\n# \"cmd-shift-t\" = \"shell::NewTab\"\n# \"cmd-d\" = \"\"\n# [disabled]\n# \"shell::NewWorktree\" = [\"cmd-n\"]\n",
                "# 키 바인딩 재정의. 저장하면 바로 반영됩니다.\n# 값은 액션 이름(예: shell::NewTab, shell::SplitRight, shell::Jump, settings::ZoomIn).\n# 빈 문자열은 그 키의 기본 바인딩을 모두 끕니다. 한 액션의 기본 키만 끄려면 [disabled]에 적습니다.\n[bindings]\n# \"ctrl-shift-t\" = \"shell::NewTab\"\n# \"ctrl-shift-d\" = \"\"\n# [disabled]\n# \"shell::NewWorktree\" = [\"ctrl-shift-n\"]\n"
            ),
            platform_text!(
                "# Key binding overrides. Saving applies changes immediately.\n# Values are action names (e.g. shell::NewTab, shell::SplitRight, settings::ZoomIn).\n# An empty string disables every default binding for that key. To disable one action's default key only, list it under [disabled].\n[bindings]\n# \"cmd-shift-t\" = \"shell::NewTab\"\n# \"cmd-d\" = \"\"\n# [disabled]\n# \"shell::NewWorktree\" = [\"cmd-n\"]\n",
                "# Key binding overrides. Saving applies changes immediately.\n# Values are action names (e.g. shell::NewTab, shell::SplitRight, settings::ZoomIn).\n# An empty string disables every default binding for that key. To disable one action's default key only, list it under [disabled].\n[bindings]\n# \"ctrl-shift-t\" = \"shell::NewTab\"\n# \"ctrl-shift-d\" = \"\"\n# [disabled]\n# \"shell::NewWorktree\" = [\"ctrl-shift-n\"]\n"
            ),
            platform_text!("# 键绑定覆盖。保存后立即应用更改。\n# 值为操作名称（例如 shell::NewTab、shell::SplitRight、settings::ZoomIn）。\n# 空字符串会禁用该键的所有默认绑定。若只想禁用一个操作的默认按键，请在 [disabled] 下列出它。\n[bindings]\n# \"cmd-shift-t\" = \"shell::NewTab\"\n# \"cmd-d\" = \"\"\n# [disabled]\n# \"shell::NewWorktree\" = [\"cmd-n\"]\n", "# 键绑定覆盖。保存后立即应用更改。\n# 值为操作名称（例如 shell::NewTab、shell::SplitRight、settings::ZoomIn）。\n# 空字符串会禁用该键的所有默认绑定。若只想禁用一个操作的默认按键，请在 [disabled] 下列出它。\n[bindings]\n# \"ctrl-shift-t\" = \"shell::NewTab\"\n# \"ctrl-shift-d\" = \"\"\n# [disabled]\n# \"shell::NewWorktree\" = [\"ctrl-shift-n\"]\n"),
        ),
        TITLE => ("설정", "Settings", "设置"),
        THEME => ("테마", "Theme", "主题"),
        SYSTEM => ("시스템", "System", "系统"),
        LIGHT => ("라이트", "Light", "浅色"),
        DARK => ("다크", "Dark", "深色"),
        DARK_THEME => ("다크 테마", "Dark theme", "深色主题"),
        THEME_MATCH => ("맞추기", "Match", "匹配"),
        THEME_MATCH_TOOLTIP => ("터미널이 {name} 테마를 쓰고 있습니다. 앱 테마의 짝으로 맞춥니다.", "Terminals use {name}. Match them to the app theme.", "终端当前使用 {name}。将其匹配为应用主题的配套终端主题。"),
        THEME_TERMINAL_NAME => ("터미널: {name}", "Terminal: {name}", "终端：{name}"),
        LIGHT_THEME => ("라이트 테마", "Light theme", "浅色主题"),
        UI_THEME_GRAPHITE => ("흑연", "Graphite", "石墨灰"),
        UI_THEME_TRENCH => ("해구", "Trench", "海沟"),
        UI_THEME_TOKYO_NIGHT => ("야광", "Tokyo Night", "Tokyo Night"),
        UI_THEME_MOCHA => ("모카", "Catppuccin Mocha", "Catppuccin Mocha"),
        UI_THEME_ROSE_PINE => ("들장미", "Rosé Pine", "Rosé Pine"),
        UI_THEME_PINE => ("해송", "Pine", "松木"),
        UI_THEME_AMETHYST => ("자수정", "Amethyst", "紫水晶"),
        UI_THEME_PEAT => ("이탄", "Peat", "泥炭"),
        UI_THEME_MOONLIGHT => ("월광", "Moonlight", "月光"),
        UI_THEME_LIMESTONE => ("석회", "Limestone", "石灰岩"),
        UI_THEME_CELADON => ("청자", "Celadon", "青瓷"),
        UI_THEME_GLACIER => ("빙하", "Glacier", "冰川"),
        UI_THEME_DUSK => ("황혼", "Dusk", "黄昏"),
        UI_THEME_DEEP => ("심해", "Deep", "深海"),
        UI_THEME_ABYSS => ("심연", "Abyss", "深渊"),
        UI_THEME_TIDEPOOL => ("조수", "Tidepool", "潮池"),
        UI_THEME_GLOW => ("발광", "Glow", "辉光"),
        UI_THEME_MIDNIGHT => ("자정", "Midnight", "午夜"),
        UI_THEME_CLASSIC => ("기본", "Classic", "经典"),
        UI_THEME_PAPER => ("종이", "Paper", "纸张"),
        ZOOM => ("UI 줌", "UI zoom", "用户界面缩放"),
        STEP_DEC => ("{name} 줄이기", "Decrease {name}", "减小 {name}"),
        STEP_INC => ("{name} 늘리기", "Increase {name}", "增大 {name}"),
        RESET => ("기본값", "Reset", "重置"),
        NOTIFICATIONS => ("알림", "Notifications", "通知"),
        ON => ("켜기", "On", "开启"),
        OFF => ("끄기", "Off", "关闭"),
        KEEP_AWAKE => ("잠자기 방지", "Keep awake", "保持唤醒"),
        AWAKE_ON => ("항상", "Always", "始终"),
        AWAKE_AGENT => ("작업 중", "While working", "工作期间"),
        AWAKE_OFF => ("끄기", "Off", "关闭"),
        OPEN_SETTINGS => ("settings.toml 열기", "Open settings.toml", "打开 settings.toml"),
        OPEN_KEYS => ("keys.toml 열기 (키 바인딩)", "Open keys.toml (key bindings)", "打开 keys.toml（键绑定）"),
        NO_STATE_DIR => ("상태 디렉터리를 찾지 못해 설정을 저장할 수 없습니다", "Cannot save settings: state directory unavailable", "无法保存设置：状态目录不可用"),
        INVALID_SETTINGS => ("설정 형식이 올바르지 않습니다", "Invalid settings format", "设置格式无效"),
        SETTINGS_CONFLICT => ("다른 프로그램이 설정을 바꿨습니다. 다시 시도하십시오", "Settings were changed by another program. Please retry", "设置已被其他程序更改。请重试"),
        LANGUAGE => ("언어", "Language", "语言"),
        KO => ("한국어", "한국어", "한국어"),
        EN => ("English", "English", "English"),
        ZH_CN => ("简体中文", "Simplified Chinese", "简体中文"),
        KEY_VALUE => ("{file}: \"{key}\" 값은 문자열이어야 합니다", "{file}: \"{key}\" must be a string", "{file}：“{key}”必须是字符串"),
        EMPTY_KEY => ("{file}: 빈 키", "{file}: empty key", "{file}：键为空"),
        TAB_ACCOUNTS => ("AI 제공자 계정", "AI Provider Accounts", "AI 提供商账户"),
        TERMINAL_THEME_IMPORTED_OK => ("테마 {count}개를 가져왔습니다.", "Imported {count} theme(s).", "已导入 {count} 个主题。"),
        TERMINAL_THEME_IMPORT_NONE => ("가져올 테마를 찾지 못했습니다.", "No themes found to import.", "没有找到可导入的主题。"),
        ACCOUNT_LOGIN => ("다시 로그인", "Sign in again", "重新登录"),
        ACCOUNT_LOGIN_REQUIRED => ("다시 로그인 필요", "Sign-in required", "需要登录"),
        ACCOUNT_WINDOW_RESET => ("리셋됨", "Reset", "重置"),
        ACCOUNT_STATUS_UNKNOWN => ("모름", "Unknown", "未知"),
        ACCOUNT_STATUS_STALE => ("오래됨", "Stale", "已过时"),
        ACCOUNT_STATUS_ERROR => ("조회 오류", "Usage error", "用量查询错误"),
        ACCOUNT_STATUS_OK => ("정상", "Up to date", "已是最新"),
        ACCOUNT_STATUS_LIMITED => ("한도 도달", "Rate limited", "已达到限额"),
        ACCOUNT_UPDATED_UNKNOWN => ("갱신 없음", "Not updated", "尚未更新"),
        ACCOUNT_UPDATED_NOW => ("방금 전", "Just now", "刚刚"),
        ACCOUNT_UPDATED_SECONDS => ("{n}초 전", "{n}s ago", "{n} 秒前"),
        ACCOUNT_UPDATED_MINUTES => ("{n}분 전", "{n}m ago", "{n} 分钟前"),
        ACCOUNT_UPDATED_HOURS => ("{n}시간 전", "{n}h ago", "{n} 小时前"),
        ACCOUNT_UPDATED_DAYS => ("{n}일 전", "{n}d ago", "{n} 天前"),
        ACCOUNT_LOGIN_UNSUPPORTED => ("이 제공자의 로그인은 CLI에서 진행해 주세요", "Sign in to this provider using its CLI", "请使用此提供商的 CLI 登录"),
        ACCOUNT_LOGIN_WAITING => ("브라우저에서 로그인 대기 중…", "Waiting for browser sign-in…", "正在等待浏览器登录…"),
        ACCOUNT_LOGIN_LINK_PREPARING => ("로그인 링크 준비 중…", "Preparing sign-in link…", "正在准备登录链接…"),
        ACCOUNT_LOGIN_LINK_COPIED_WAITING => ("로그인 링크를 복사했습니다. 브라우저에 붙여넣어 로그인하세요…", "Sign-in link copied. Paste it in your browser to sign in…", "登录链接已复制。请在浏览器中粘贴链接以登录…"),
        ACCOUNT_LOGIN_COPY_LINK => ("로그인 링크 복사", "Copy sign-in link", "复制登录链接"),
        ACCOUNT_LOGIN_COPY_LINK_SHORT => ("링크 복사", "Copy link", "复制链接"),
        ACCOUNT_LOGIN_LINK_COPIED => ("링크 복사됨", "Link copied", "链接已复制"),
        ACCOUNT_LOGIN_CANCEL => ("로그인 취소", "Cancel sign-in", "取消登录"),
        ACCOUNT_LOGIN_CANCELLING => ("취소 중…", "Cancelling…", "正在取消…"),
        ACCOUNT_LOGIN_FAILED => ("로그인에 실패했습니다. 다시 시도해 주세요", "Sign-in failed. Please try again", "登录失败。请重试"),
        ACCOUNT_LOGIN_TIMED_OUT => ("브라우저 로그인이 시간 초과됐습니다. 다시 시도해 주세요", "Browser sign-in timed out. Please try again", "浏览器登录超时。请重试"),
        ACCOUNT_LOGIN_SPAWN_FAILED => ("로그인 명령을 시작하지 못했습니다. 다시 시도해 주세요", "Could not start the sign-in command. Please try again", "无法启动登录命令。请重试"),
        AGY_LOGIN_GUIDE => ("계정별 프로필을 만든 뒤 터미널에서 Google 로그인을 선택하세요. 표시된 링크를 브라우저에서 열고 인증 코드를 터미널에 붙여넣으세요. 로그인 정보는 이 계정에 저장됩니다.", "Create an account profile, then select Google sign-in in the terminal. Open the displayed link in your browser and paste the authorization code into the terminal. Credentials are saved to this account.", "创建账户配置，然后在终端中选择 Google 登录。在浏览器中打开显示的链接，并将授权码粘贴到终端。凭据将保存到此账户。"),
        OPENCODE_LOGIN_GUIDE => ("계정별 프로필을 만든 뒤 터미널에서 사용할 제공자를 선택하고 로그인합니다. 로그인 정보는 이 계정에 저장됩니다.", "Create an account profile, then choose a provider and sign in in the terminal. Credentials are saved to this account.", "创建账户配置，然后在终端中选择提供商并登录。凭据将保存到此账户。"),
        REMOTE_CLI_LOGIN_GUIDE => ("원격 호스트에 계정 프로필을 만든 뒤 원격 터미널에서 로그인합니다. 로그인 정보는 원격 호스트의 해당 프로필에 저장됩니다.", "Create an account profile on the remote host, then sign in in the remote terminal. Credentials are saved to that profile on the remote host.", "在远程主机上创建账户配置，然后在远程终端中登录。凭据将保存到远程主机上的该配置中。"),
        ACCOUNTS_HOST_TITLE => ("대상 호스트", "Target host", "目标主机"),
        ACCOUNTS_HOST_DESC => ("선택한 호스트의 AI 제공자 프로필과 사용량을 관리합니다.", "Manage AI provider profiles and usage on the selected host.", "管理所选主机上的 AI 提供商配置和用量。"),
        OPENCODE_LOGIN_RUN => ("터미널에서 실행", "Run in terminal", "在终端中运行"),
        OPENCODE_LOGIN_DISMISS => ("닫기", "Close", "关闭"),
        OPENCODE_APIKEY_TITLE => ("OpenCode Go API 키", "OpenCode Go API key", "OpenCode Go API 密钥"),
        OPENCODE_APIKEY_DESC => ("선택 입력. 저장하면 /connect 키·OPENCODE_API_KEY보다 먼저 씁니다.", "Optional override. When saved, it is used before the key saved by /connect or OPENCODE_API_KEY.", "可选替代项。保存后，将优先于通过 /connect 或 OPENCODE_API_KEY 保存的密钥使用。"),
        OPENCODE_APIKEY_PLACEHOLDER => ("/connect 키·OPENCODE_API_KEY를 쓰려면 비워 두세요", "Leave blank to use the key saved by /connect or OPENCODE_API_KEY", "留空以使用 /connect 或 OPENCODE_API_KEY 保存的密钥"),
        OPENCODE_APIKEY_HELP => ("상태 바 사용량 조회에 씁니다. 아래 세션 쿠키는 구형 콘솔(OpenCode Black) 계정에만 필요합니다.", "Used for OpenCode Go usage in the status bar. The session cookie below is only needed for legacy console (OpenCode Black) accounts.", "用于在状态栏中显示 OpenCode Go 使用情况，下面的会话 Cookie 仅旧版控制台 (OpenCode Black) 账号需要"),
        OPENCODE_APIKEY_SAVED => ("저장됨", "Saved", "已保存"),
        OPENCODE_APIKEY_NOT_SAVED => ("미저장", "Not saved", "未保存"),
        OPENCODE_APIKEY_SAVE => ("저장", "Save", "保存"),
        OPENCODE_APIKEY_REPLACE => ("바꾸기", "Replace", "替换"),
        OPENCODE_APIKEY_CLEAR => ("지우기", "Clear", "清除"),
        OPENCODE_APIKEY_EMPTY => ("API 키를 입력해 주세요", "Enter an API key", "输入 API 密钥"),
        TAB_AGENTS => ("에이전트", "Agents", "智能体"),
        TAB_INSTALL => ("설치", "Install", "安装"),
        MACHINES_ADD => ("머신 추가", "Add machine", "添加设备"),
        MACHINES_THIS_COMPUTER => ("이 컴퓨터", "This computer", "此电脑"),
        MACHINES_INVITE => ("초대 링크", "Invitation link", "邀请链接"),
        MACHINES_SSH => ("SSH", "SSH", "SSH"),
        MACHINES_LOCAL_SECTION => ("들어오는 접속", "Incoming access", "入站访问"),
        MACHINES_REMOTE_SECTION => ("원격 머신", "Remote machines", "远程设备"),
        MACHINES_MANAGE_INVITE => ("접속 관리", "Manage access", "管理访问权限"),
        MACHINES_INVITE_ROUTE_DESC => ("초대 링크로 연결한 Krill", "Krill connected through an invitation link", "通过邀请链接连接的 Krill"),
        MACHINES_EMPTY_REMOTE => ("아직 원격 머신이 없습니다.", "No remote machines yet.", "还没有远程设备。"),
        MACHINES_ADD_DESC => ("머신에 연결할 방법을 선택하세요.", "Choose how to connect to the machine.", "选择连接到设备的方式。"),
        TAB_REMOTE_KRILL => ("원격 Krill", "Remote Krill", "远程 Krill"),
        TAB_SHORTCUTS => ("단축키", "Shortcuts", "快捷键"),
        SEARCH_SETTINGS => ("설정 찾기", "Find a setting", "查找设置"),
        SEARCH_RESULTS => ("'{query}' 결과 {count}개. ↑↓ 고르기, Enter 이동, Esc 지우기", "Results for \"{query}\": {count}. ↑↓ to select, Enter to go, Esc to clear", "“{query}”的搜索结果：{count}。按 ↑↓ 选择，按 Enter 前往，按 Esc 清除"),
        SEARCH_EMPTY_TITLE => ("검색 결과 없음", "No matching settings", "没有匹配的设置"),
        SEARCH_EMPTY_DESC => ("'{query}'와(과) 일치하는 설정을 찾지 못했습니다.", "No settings found for \"{query}\".", "未找到与“{query}”匹配的设置。"),
        SEARCH_CLEAR => ("검색어 지우기", "Clear search", "清除搜索"),
        TAB_ACCOUNTS_DESC => ("제공자별 로그인 프로필을 관리하고 한도 도달 시 자동 계정 전환을 설정합니다.", "Manage provider sign-in profiles and configure automatic account switching on rate limits.", "管理提供商登录配置，并设置在触发限额时自动切换账户。"),
        TAB_INSTALL_DESC => ("프론티어 AI CLI, 필수 개발 도구(Git, Node.js, gh), 런타임을 원클릭으로 설치하고 셸 에일리어스를 설정합니다.", "Install frontier AI CLIs, core developer tools (Git, Node.js, gh), and runtimes in one click, and configure shell aliases.", "一键安装前沿 AI CLI、核心开发工具（Git、Node.js、gh）和运行时，并配置 shell 别名。"),
        TAB_REMOTE_KRILL_DESC => ("초대 링크로 다른 컴퓨터의 Krill에 연결하고 이 컴퓨터의 접속 허용과 페어링된 기기를 관리합니다.", "Connect to Krill on another computer with an invite link, manage incoming access, and review paired devices.", "通过邀请链接连接到另一台电脑上的 Krill，管理入站访问，并查看已配对的设备。"),
        TAB_MOBILE_DESC => ("QR 코드로 스마트폰을 페어링해 밖에서도 터미널과 에이전트 세션을 제어합니다.", "Pair your phone via QR code to monitor and control terminal and agent sessions remotely.", "通过二维码配对手机，以远程监控和控制终端及智能体会话。"),
        TAB_VOICE => ("음성 / Pipito", "Voice / Pipito", "语音 / Pipito"),
        TAB_VOICE_DESC => ("로컬 Pipito 앱으로 음성 받아쓰기, 문장 다듬기, 자동 학습 단어장을 관리합니다.", "Configure local Pipito voice dictation, AI refinement, shortcut, and auto-learned vocabulary.", "配置本地 Pipito 语音听写、AI 润色、快捷键和自动学习的词汇。"),
        VOICE_PIPITO_STATUS => ("Pipito 연결 상태", "Pipito connection", "Pipito 连接"),
        VOICE_STATUS_READY => ("연결됨", "Connected", "已连接"),
        VOICE_STATUS_LOADING => ("로딩 중", "Loading", "加载中"),
        VOICE_STATUS_NOT_RUNNING => ("Pipito 미실행", "Pipito not running", "Pipito 未运行"),
        VOICE_STATUS_NOT_INSTALLED => ("Pipito 미설치", "Pipito not installed", "未安装 Pipito"),
        VOICE_STATUS_CHECKING => ("확인 중…", "Checking…", "检查中…"),
        VOICE_STATUS_DESC => ("로컬 Pipito 브리지에 연결해 음성을 텍스트로 변환합니다.", "Connects to your running local Pipito app for private voice dictation.", "连接到正在运行的本地 Pipito 应用，进行私密语音听写。"),
        VOICE_STATUS_READY_DESC => ("Pipito v{version} 로컬 브리지에 연결되었습니다.", "Connected to local Pipito v{version} bridge.", "已连接到本地 Pipito v{version} 桥接服务。"),
        VOICE_STATUS_NOT_RUNNING_DESC => ("Pipito 앱을 실행하면 자동으로 연결됩니다.", "Launch the Pipito app to enable dictation automatically.", "启动 Pipito 应用即可自动启用听写。"),
        VOICE_STATUS_NOT_INSTALLED_DESC => ("Pipito 앱이 설치되어 있지 않습니다. 로컬 Pipito 설치 후 다시 확인하세요.", "Pipito app was not detected on this computer. Install Pipito and refresh.", "此电脑上未检测到 Pipito 应用。请安装 Pipito 后刷新。"),
        VOICE_REFRESH => ("새로고침", "Refresh", "刷新"),
        VOICE_REFINE_TITLE => ("문장 다듬기 (AI Refine)", "AI Refine", "AI 润色"),
        VOICE_REFINE_DESC => ("받아쓴 문장의 오탈자와 문맥을 Pipito가 자연스럽게 다듬습니다. 모바일 PWA와 동기화됩니다.", "Let Pipito refine dictated text using session context. Synced with mobile PWA.", "让 Pipito 使用会话上下文润色听写文本。与移动端 PWA 同步。"),
        VOICE_SHORTCUT_TITLE => ("받아쓰기 단축키", "Dictation shortcut", "听写快捷键"),
        VOICE_SHORTCUT_DESC => ("키캡을 눌러 Krill 창에서 음성 입력을 시작·종료할 단축키를 바꾸세요.", "Click the keycap to change the shortcut for starting and stopping dictation in Krill.", "点击键帽，更改在 Krill 中开始和停止听写的快捷键。"),
        VOICE_SHORTCUT_RECORDING => ("새 단축키 조합을 누르세요 (Esc로 취소).", "Press a new modifier + key combination (Esc to cancel).", "请按下新的修饰键 + 按键组合（按 Esc 取消）。"),
        VOICE_SHORTCUT_PRESS_KEY => ("키를 누르세요…", "Press keys…", "按下按键…"),
        VOICE_SHORTCUT_RESET => ("초기화", "Reset", "重置"),
        VOICE_VOCAB_TITLE => ("자동 학습 단어장 ({count})", "Auto-learned vocabulary ({count})", "自动学习的词汇（{count}）"),
        VOICE_VOCAB_DESC => ("Krill 프롬프트 기록과 전송 전 수정에서 자주 쓰는 고유어·파일명을 자동으로 익힙니다.", "Learns frequent identifiers, filenames, and corrections from your Krill prompts automatically.", "自动从你的 Krill 提示词中学习常用标识符、文件名和更正。"),
        VOICE_ADD_WORD_PLACEHOLDER => ("고정할 단어 입력 (예: Pipito, krilld)…", "Add pinned word (e.g. Pipito, krilld)…", "添加固定词汇（例如 Pipito、krilld）…"),
        VOICE_ADD_WORD => ("추가", "Add", "添加"),
        VOICE_VOCAB_EMPTY => ("아직 학습된 단어가 없습니다. 프롬프트를 보내거나 직접 추가해 보세요.", "No learned words yet. Send prompts or add words manually.", "还没有学习到词汇。发送提示词或手动添加词汇。"),
        VOICE_START_TOOLTIP => ("음성 입력 시작", "Start voice dictation", "开始语音听写"),
        VOICE_STOP_TOOLTIP => ("녹음 중지 및 변환", "Stop and transcribe", "停止并转写"),
        VOICE_CANCEL_TOOLTIP => ("녹음 취소", "Cancel dictation", "取消听写"),
        VOICE_TRANSCRIBING => ("변환 중…", "Transcribing…", "正在转写…"),
        VOICE_PILL_LISTENING => ("듣는 중", "Listening", "正在聆听"),
        VOICE_PILL_TRANSCRIBING => ("받아쓰는 중", "Transcribing", "正在转写"),
        VOICE_PILL_DONE => ("입력 완료", "Inserted", "已插入"),
        VOICE_PILL_CANCELLED => ("녹음 취소", "Cancelled", "已取消"),
        VOICE_PILL_NO_SPEECH => ("음성 없음", "No speech", "未检测到语音"),
        VOICE_PILL_FAILED => ("변환 실패", "Failed", "失败"),
        VOICE_STREAM_STOPPED => ("음성 스트림 작업자가 중지되었습니다.", "Voice stream worker stopped.", "语音流工作进程已停止。"),
        VOICE_TRANSCRIBE_TIMEOUT => ("음성 변환 시간이 초과되었습니다.", "Voice transcription timed out.", "语音转写超时。"),
        SYSTEM_DEFAULT => ("시스템 기본값", "System default", "系统默认"),
        SYSTEM_DEFAULT_EMAIL => ("시스템 기본값: {email}", "System default: {email}", "系统默认：{email}"),
        SYSTEM_DEFAULT_DESC_ON_HOST => ("현재 {host}의 {provider} 로그인을 사용하세요.", "Use the current {provider} login on {host}.", "使用 {host} 上当前的 {provider} 登录。"),
        SYSTEM_DEFAULT_DESC => ("현재 이 기기 {provider} 로그인을 사용하세요.", "Use the current {provider} login on this device.", "使用此设备上当前的 {provider} 登录。"),
        ACCOUNTS_SUBHEADER => ("계정", "Accounts", "账户"),
        PROVIDER_CLAUDE_DESC => ("Claude Code 세션을 실행할 계정을 선택하세요. 선택 사항은 이 호스트의 새 세션에 적용됩니다.", "Choose which account runs Claude Code sessions. Selection applies to new sessions on this host.", "选择用于运行 Claude Code 会话的账户。选择会应用于此主机上的新会话。"),
        PROVIDER_CODEX_DESC => ("Codex 세션을 실행할 계정을 선택하세요. 선택 사항은 이 호스트의 새 세션에 적용됩니다.", "Choose which account runs Codex sessions. Selection applies to new sessions on this host.", "选择用于运行 Codex 会话的账户。选择会应用于此主机上的新会话。"),
        PROVIDER_AGY_DESC => ("agy가 저장한 자체 계정을 사용합니다. 전환하면 새 agy 세션에 적용됩니다.", "Uses agy's own saved accounts. Switching applies to new agy sessions.", "使用 agy 自己保存的账户。切换会应用于新的 agy 会话。"),
        AGY_TERMINAL_DESC_WINDOWS => ("agy가 저장한 자체 계정을 사용합니다. 전환하면 호스트의 기본 agy 자격 증명에 적용됩니다.", "Uses agy's own saved accounts. Switching applies to the host default agy credential.", "使用 agy 自己保存的账户。切换会应用于主机默认的 agy 凭据。"),
        AGY_REFRESH_ACCOUNTS => ("계정 새로고침", "Refresh accounts", "刷新帐户"),
        AGY_LOAD_FAILED => ("agy 계정을 불러올 수 없습니다", "Couldn't load agy accounts", "无法加载 agy 账户"),
        AGY_VAULT_LOCKED_TITLE => ("이전 버전에서 저장한 계정 저장소가 잠겨 있습니다", "Saved account vault from a previous version is locked", "旧版本保存的账户存储库已锁定"),
        AGY_VAULT_LOCKED_DESC => ("현재 agy 로그인은 그대로 사용할 수 있습니다. 잠긴 저장소를 안전하게 백업·초기화하고 현재 로그인을 다시 저장하세요.", "Your current agy login still works. Back up and reset the locked vault to re-save your current account with upgrade-safe protection.", "当前的 agy 登录仍然可用。请备份并重置已锁定的存储库，以使用可安全升级的保护重新保存当前账户。"),
        AGY_VAULT_RECOVER => ("백업 후 초기화", "Back up & reset", "备份并重置"),
        AGY_RETRY => ("다시 시도", "Retry", "重试"),
        AGY_LOADING => ("계정 불러오는 중…", "Loading accounts…", "正在加载账户…"),
        AGY_NOT_SIGNED_IN => ("로그인되지 않음", "Not signed in", "未登录"),
        AGY_RUN_AGY => ("이 호스트에서 agy를 실행해 로그인하세요", "Run agy on this host to sign in", "在此主机上运行 agy 以登录"),
        AGY_SIGN_IN_HELP => ("로그인 도움말", "Sign-in help", "登录帮助"),
        AGY_CURRENT_LOGIN => ("현재 agy 로그인", "Current agy login", "当前 agy 登录账户"),
        AGY_CURRENT_NOT_SAVED => ("현재 agy 로그인 · 저장되지 않음", "Current agy login · not saved", "当前 agy 登录账户 · 未保存"),
        AGY_NO_EMAIL_NOT_SAVED => ("agy가 이메일을 보고하지 않음 · 저장되지 않음", "agy didn't report an email · not saved", "agy 未提供邮箱 · 未保存"),
        AGY_SAVE_SHORT => ("저장", "Save", "保存"),
        AGY_SAVED_ACCOUNT => ("저장된 Google 계정", "Saved Google account", "已保存的 Google 帐户"),
        AGY_ACTIVE => ("사용 중", "Active", "当前"),
        AGY_REMOVE => ("제거", "Remove", "移除"),
        AGY_USAGE_REFRESH => ("사용량 새로고침", "Refresh usage", "刷新用量"),
        AGY_USAGE_READING => ("세션: {session} · 주간: {weekly}", "Session: {session} · Weekly: {weekly}", "会话：{session} · 每周：{weekly}"),
        AGY_READ_AT => ("{time}에 조회", "Read {time}", "读取于 {time}"),
        AGY_LAST_READING => ("{reading} · {time}에 조회", "{reading} · Read {time}", "{reading} · 读取于 {time}"),
        AGY_NO_READING => ("사용량을 알 수 없음: 아직 조회하지 않음", "Usage unknown: not read yet", "用量未知：尚未读取"),
        AGY_CHANGED => ("네이티브 계정이 변경되었습니다. agy를 실행하기 전에 저장된 계정을 다시 선택하세요.", "The native account changed. Select a saved account again before launching agy.", "本机帐户已更改，在启动 agy 之前再次选择已保存的帐户"),
        AGY_WINDOWS_CHANGED => ("호스트 기본 계정이 변경되었습니다. 저장된 계정을 선택해 다시 적용하세요.", "The host default account changed. Select a saved account to apply it again.", "主机默认账户已更改，请选择已保存的账户以重新应用"),
        AGY_STALE_USAGE => ("사용량을 조회하는 동안 네이티브 계정이 변경되었습니다. 사용량을 다시 새로고침하세요.", "The native account changed while reading usage. Refresh usage again.", "读取用量时原生账户已更改。请再次刷新用量。"),
        AGY_ADD_ACCOUNT_HELP => ("계정을 추가하려면 agy에서 /logout을 실행하고 다시 로그인한 뒤 여기에서 저장하세요.", "To add an account, run /logout in agy, sign in again, then Save it here.", "要添加账户，请在 agy 中运行 /logout 并重新登录，然后在这里点击“保存”。"),
        AGY_SIGN_IN_GOOGLE => ("Google로 로그인", "Sign in with Google", "使用 Google 登录"),
        AGY_ADD_ACCOUNT_IN_APP => ("다른 Google 계정으로 로그인합니다. 두 계정 모두 여기에 저장되어 서로 전환할 수 있습니다.", "Sign in to another Google account. Both stay saved here to switch between.", "登录另一个 Google 账户。两个账户都会保存在此处，以便切换。"),
        AGY_SIGN_IN_STARTING => ("로그인을 시작하는 중…", "Starting sign-in…", "正在开始登录…"),
        AGY_SIGN_IN_FINISH_IN_BROWSER => ("브라우저에서 마친 뒤 코드를 붙여넣으세요.", "Finish in your browser, then paste the code.", "在浏览器中完成登录，然后粘贴授权码。"),
        AGY_SIGN_IN_VERIFYING => ("로그인을 마무리하는 중…", "Finishing sign-in…", "正在完成登录…"),
        AGY_SIGN_IN_OTHER_WINDOW => ("다른 창에서 로그인이 진행 중입니다.", "Sign-in is in progress in another window.", "正在另一个窗口中登录。"),
        AGY_SIGN_IN_EXPIRED => ("로그인 시간이 초과되었습니다. 다시 시도하세요.", "Sign-in timed out. Try again.", "登录超时，请重试"),
        AGY_SIGN_IN_FAILED => ("로그인하지 못했습니다. 다시 시도하세요.", "Sign-in failed. Try again.", "登录失败，请重试"),
        AGY_SIGN_IN_CANCEL => ("로그인 취소", "Cancel sign-in", "取消登录"),
        AGY_SIGN_IN_PASTE_CODE => ("코드를 붙여넣으세요", "Paste the code", "粘贴授权码"),
        AGY_SIGN_IN_CONTINUE => ("계속", "Continue", "继续"),
        AGY_SIGN_IN_PAGE_DIDNT_OPEN => ("페이지가 열리지 않았나요?", "Page didn't open?", "页面没有打开？"),
        AGY_SIGN_IN_COPY_LINK => ("로그인 링크 복사", "Copy the sign-in link", "复制登录链接"),
        AGY_SIGN_IN_COPIED => ("복사됨", "Copied", "已复制"),
        AGY_SIGN_IN_BAD_ANSWER => ("로그인 후 Google이 보여 주는 코드 또는 그 페이지의 주소를 붙여넣고 다시 시도하세요.", "Paste the code Google shows after you sign in, or the address of that page, then try again.", "粘贴登录后 Google 显示的授权码，或该页面的地址，然后重试。"),
        AGY_LAUNCHES_USE => ("새로 실행하는 agy는 이 계정을 사용합니다", "New agy launches use this account", "新启动的 agy 将使用此账户"),
        AGY_LOGIN_NOW => ("현재 agy 로그인", "agy's login right now", "agy 当前的登录"),
        AGY_TIME_JUST_NOW => ("방금 전", "just now", "刚刚"),
        AGY_TIME_MINUTES_AGO => ("{n}분 전", "{n}m ago", "{n} 分钟前"),
        AGY_TIME_HOURS_AGO => ("{n}시간 전", "{n}h ago", "{n} 小时前"),
        AGY_TIME_DAYS_AGO => ("{n}일 전", "{n}d ago", "{n} 天前"),
        PROVIDER_OPENCODE_DESC => ("OpenCode 세션을 실행할 프로필을 선택하세요. 선택 사항은 이 호스트의 새 세션에 적용됩니다.", "Choose which profile runs OpenCode sessions. Selection applies to new sessions on this host.", "选择用于运行 OpenCode 会话的配置。选择会应用于此主机上的新会话。"),
        ACCOUNTS_EMPTY_HINT => ("{host}에 추가한 계정이 없습니다. '계정 추가'로 시스템 기본값과 따로 로그인할 수 있습니다.", "No accounts added on {host}. Use \"Add account\" to sign in apart from the system default.", "在 {host} 上尚未添加账户。使用“添加账户”登录系统默认之外的账户。"),
        ACCOUNTS_THIS_DEVICE => ("이 기기", "this device", "此设备"),
        PROVIDERS_NOT_INSTALLED => ("설치 안 됨 ({n})", "Not installed ({n})", "未安装（{n}）"),
        ACCOUNTS_REFRESH => ("사용량 새로고침", "Refresh usage", "刷新用量"),
        PROVIDER_SHOW_IN_STATUS_BAR => ("하단바 표시", "Show in status bar", "在状态栏中显示"),
        ACCOUNTS_ADD => ("계정 추가", "Add account", "添加账户"),
        ACCOUNTS_ADD_COPY_LINK => ("링크 복사로 추가", "Add via copied link", "通过复制的链接添加"),
        ACCOUNTS_OPEN_TOML => ("accounts.toml 열기", "Open accounts.toml", "打开 accounts.toml"),
        ACCOUNT_SWITCH => ("전환", "Switch", "切换"),
        ACCOUNT_IN_USE => ("사용 중", "In use", "使用中"),
        ACCOUNT_REMOVE_HINT => (
            platform_text!(
                "등록을 지우고 Krill이 만든 프로필 폴더(로그인 정보·기록 포함)를 홈 폴더의 .Trash에 보관합니다. 복원하려면 보관 폴더를 원래 위치로 옮기고 계정을 다시 등록하세요. 직접 지정한 폴더는 그대로 둡니다. 사용 중인 계정이면 시스템 기본값으로 돌아갑니다.",
                "등록을 지우고 Krill이 만든 프로필 폴더(로그인 정보·기록 포함)를 휴지통에 보관합니다. 복원하려면 보관 폴더를 원래 위치로 옮기고 계정을 다시 등록하세요. 직접 지정한 폴더는 그대로 둡니다. 사용 중인 계정이면 시스템 기본값으로 돌아갑니다."
            ),
            platform_text!(
                "Removes the account and archives the Krill-created profile folder (sign-in and history) in .Trash in your home folder. To restore, move the archived folder to its original location and register the account again. Folders you chose yourself are kept. If it is in use, Krill falls back to the system default.",
                "Removes the account and moves the Krill-created profile folder (sign-in and history) to the Trash. To restore, move the archived folder to its original location and register the account again. Folders you chose yourself are kept. If it is in use, Krill falls back to the system default."
            ),
            platform_text!("移除该账户，并将 Krill 创建的配置文件夹（登录信息和历史记录）归档到主文件夹下的 .Trash 中。要恢复，请将已归档的文件夹移至原位置并重新注册该账户。你自行选择的文件夹会保留。如果该账户正在使用中，Krill 会回退到系统默认账户。", "移除该账户，并将 Krill 创建的配置文件夹（登录信息和历史记录）移至回收站。要恢复，请将已归档的文件夹移至原位置并重新注册该账户。你自行选择的文件夹会保留。如果该账户正在使用中，Krill 会回退到系统默认账户。"),
        ),
        ACCOUNT_REMOVE_ORCA_HINT => ("Krill 목록에서만 지웁니다. Orca 앱과 Orca의 로그인 정보는 그대로 둡니다.", "Removes it from Krill's list only. Orca and its sign-in are left untouched.", "仅将其从 Krill 列表中移除。Orca 及其登录信息保持不变。"),
        ACCOUNT_REMOVE_TITLE => ("{name} 계정을 제거할까요?", "Remove {name}?", "移除 {name}？"),
        ACCOUNT_MORE => ("계정 작업 더 보기", "More account actions", "更多账户操作"),
        ACCOUNT_SIGN_IN_TO_USE => ("이 계정을 쓰려면 다시 로그인하세요", "Sign in again to use this account", "请重新登录以使用此账户"),
        ACCOUNTS_ACTIVE => ("활성 계정", "Active account", "当前账户"),
        ACCOUNTS_ACTIVE_HINT => ("활성 계정은 새 세션에 적용, 실행 중인 세션은 그대로", "The active account applies to new sessions, running sessions keep theirs", "当前账户应用于新会话；正在运行的会话保留各自账户"),
        ACCOUNT_METERS_MORE => ("지표 {n}개 더 보기", "Show {n} more meters", "显示另外 {n} 项指标"),
        ACCOUNT_METERS_LESS => ("지표 {n}개 접기", "Hide {n} meters", "隐藏 {n} 项指标"),
        CONNECTION_CHECKING => ("확인 중", "Checking", "检查中"),
        CONNECTION_CONNECTED => ("연결됨", "Connected", "已连接"),
        CONNECTION_NOT_INSTALLED => ("설치 안 됨", "Not installed", "未安装"),
        CONNECTION_CHECK_FAILED => ("확인 실패", "Check failed", "检查失败"),
        CONNECTION_TOOLTIP => ("{connection} · 사용량 {usage} · {updated}", "{connection} · usage {usage} · {updated}", "{connection} · 用量 {usage} · {updated}"),
        ACCOUNT_DELETE_BUSY => ("이 계정 프로필로 실행한 세션이 남아 있어 삭제할 수 없습니다. 세션을 닫은 뒤 다시 시도하세요.", "A session launched with this account profile is still open. Close it and try again.", "使用此账户配置启动的会话仍处于打开状态。请关闭该会话后重试。"),
        ACCOUNT_RENAME => ("이름 변경", "Rename", "重命名"),
        ACCOUNT_RENAME_SAVE => ("저장", "Save", "保存"),
        ACCOUNT_RENAME_CANCEL => ("취소", "Cancel", "取消"),
        ACCOUNT_DUPLICATE_HOST => ("시스템 기본값과 같은 로그인", "Same sign-in as system default", "登录信息与系统默认相同"),
        ACCOUNT_DUPLICATE => ("{label}과(와) 같은 로그인", "Same sign-in as {label}", "登录信息与 {label} 相同"),
        ORPHANS_TITLE => ("등록되지 않은 프로필 폴더 {count}개", "{count} unregistered profile folders", "{count} 个未注册的配置文件夹"),
        ORPHANS_DESC => (
            platform_text!(
                "이전에 제거한 계정이 남긴 폴더입니다. 홈 폴더의 .Trash에 보관하며, 실행 중 세션이 쓰는 폴더는 건너뜁니다. 복원하려면 원래 위치로 옮기고 계정을 다시 등록하세요.",
                "이전에 제거한 계정이 남긴 폴더입니다. 휴지통에 보관하며, 실행 중 세션이 쓰는 폴더는 건너뜁니다. 복원하려면 원래 위치로 옮기고 계정을 다시 등록하세요."
            ),
            platform_text!(
                "Left behind by previously removed accounts. Archived in .Trash in your home folder; folders used by open sessions are skipped. To restore, move the folder back and register the account again.",
                "Left behind by previously removed accounts. Moved to the Trash; folders used by open sessions are skipped. To restore, move the folder back and register the account again."
            ),
            platform_text!("由之前移除的账户遗留。将归档到主文件夹下的 .Trash 中；正在打开的会话所使用的文件夹会跳过。要恢复，请将文件夹移回原位并重新注册该账户。", "由之前移除的账户遗留。将移至回收站；正在打开的会话所使用的文件夹会跳过。要恢复，请将文件夹移回原位并重新注册该账户。"),
        ),
        ORPHANS_PURGE => ("휴지통으로 이동", "Move to Trash", "移至回收站"),
        ACCOUNT_REMOVE => ("제거", "Remove", "移除"),
        ACCOUNT_ORCA_MANAGED => ("Krill에서 실행 불가(Orca 관리)", "Can't run in Krill (managed by Orca)", "无法在 Krill 中运行（由 Orca 管理）"),
        ACCOUNTS_DAEMON_REQUIRED => ("백그라운드 서비스에 연결될 때까지 계정 정보는 읽기 전용입니다.", "Background service connection required. Accounts are read-only until connected.", "需要连接到后台服务。连接前账户为只读。"),
        ACCOUNTS_DAEMON_RESTART_REQUIRED => ("백그라운드 서비스가 이 계정 기능을 지원하지 않습니다. 데몬을 재시작하세요.", "Background service does not support this account feature. Restart the daemon.", "后台服务不支持此账户功能。请重启守护进程。"),
        HANDOFF_RETAINED => ("새 계정 대화 준비가 끝나지 않아 기존 대화를 닫은 뒤 새 세션을 남겨 두었습니다. 직접 선택해 이어서 진행하세요.", "Kept the new session for manual selection after the original ended. Held input was not sent.", "原会话结束后，已保留新会话供你手动选择。暂存的输入未发送。"),
        HANDOFF_PRESERVED => ("실행 중인 일부 대화를 이 계정으로 전환하지 못해 기존 대화를 유지했습니다.", "Couldn't switch a running session to this account. Kept the original session.", "无法将正在运行的会话切换到此账户。已保留原会话。"),
        HANDOFF_FAILED => ("계정 전환을 마무리하지 못해 기존 대화를 유지했습니다.", "Couldn't finish switching accounts. Kept the original session.", "无法完成账户切换。已保留原会话。"),
        ACCOUNTS_ACTION_FAILED => ("계정 작업을 완료하지 못했습니다. 잠시 후 다시 시도하세요.", "Couldn't complete the account action. Try again later.", "无法完成账户操作。请稍后重试。"),
        ACCOUNTS_PROFILE_MISSING => ("새 계정 프로필을 찾을 수 없습니다. 다시 로그인해 주세요.", "Couldn't find the new account profile. Try signing in again.", "找不到新的账户配置。请重新登录。"),
        REMOTE_HOST_DISCONNECTED => ("원격 호스트 연결이 끊겼습니다.", "Remote host disconnected.", "远程主机已断开连接。"),
        IO_CONNECTION_LOST => ("백그라운드 서비스와의 연결이 끊겼습니다. 잠시 후 다시 시도하세요.", "Lost connection to the background service. Try again in a moment.", "与后台服务的连接已断开。请稍后重试。"),
        IO_CONNECTION_REFUSED => ("백그라운드 서비스에 연결할 수 없습니다. 잠시 후 다시 시도하세요.", "Couldn't connect to the background service. Try again in a moment.", "无法连接到后台服务。请稍后重试。"),
        IO_TIMED_OUT => ("응답 시간이 초과되었습니다. 잠시 후 다시 시도하세요.", "The request timed out. Try again in a moment.", "请求超时。请稍后重试。"),
        IO_PERMISSION_DENIED => ("필요한 파일이나 작업 권한이 없습니다.", "Permission was denied for this action.", "此操作被拒绝授权。"),
        IO_NOT_FOUND => ("필요한 파일이나 프로그램을 찾을 수 없습니다.", "Couldn't find the required file or program.", "找不到所需的文件或程序。"),
        IO_GENERIC => ("작업을 완료하지 못했습니다. 잠시 후 다시 시도하세요.", "Couldn't complete the operation. Try again in a moment.", "无法完成操作。请稍后重试。"),
        PROVIDER_CLI_NOT_FOUND => ("이 계정 CLI 실행 파일을 찾을 수 없습니다. 설치 상태를 확인하세요.", "Couldn't find this account's CLI executable. Check that it is installed.", "找不到此账户的 CLI 可执行文件。请检查是否已安装。"),
        ACCOUNT_USAGE_EMPTY => ("5h — · 7d —", "5h — · 7d —", "5 小时 — · 7 天 —"),
        ACCOUNT_USAGE_RESET_SOON => ("곧 리셋", "Resetting soon", "即将重置"),
        ACCOUNT_USAGE_RESET_M => ("{m}분 후 리셋", "{m}m until reset", "{m} 分钟后重置"),
        ACCOUNT_USAGE_RESET_HM => ("{h}시간 {m}분 후 리셋", "{h}h {m}m until reset", "{h} 小时 {m} 分钟后重置"),
        ACCOUNT_USAGE_RESET_DH => ("{d}일 {h}시간 후 리셋", "{d}d {h}h until reset", "{d} 天 {h} 小时后重置"),
        ACCOUNT_USAGE_RESET_STALE => ("갱신 필요", "Refresh needed", "需要刷新"),
        AGENTS_DESC => ("에이전트 프로필과 권한 정책을 관리하고, Grok·Muse 등 추가 프로바이더를 등록합니다.", "Manage agent profiles and permission policy, and add providers like Grok or Muse.", "管理智能体配置和权限策略，并添加 Grok、Muse 等提供商。"),
        AGENTS_PROFILES_TITLE => ("에이전트 실행 프로필", "Agent Launch Profiles", "智能体启动配置"),
        AGENTS_PROFILES_DESC => ("명령어·인자·환경변수는 행을 펼치거나 파일에서 고칩니다.", "Edit command, arguments, and environment variables by expanding a row or in the file.", "展开某一行或在文件中编辑命令、参数和环境变量。"),
        AGENT_CMD => ("실행 명령어", "Command", "命令"),
        AGENT_CMD_EMPTY => ("실행 명령어가 비어 있습니다.", "Command cannot be empty.", "命令不能为空。"),
        AGENT_DOCS => ("문서", "Docs", "文档"),
        AGENT_REMOVE => ("제거", "Remove", "移除"),
        AGENT_REMOVED => ("{name} 프로바이더를 제거했습니다.", "Removed {name} provider.", "已移除 {name} 提供商。"),
        AGENT_ARGS => ("추가 인자 (공백으로 구분)", "Extra arguments (space-separated)", "附加参数（以空格分隔）"),
        AGENT_ENV => ("환경변수 (한 줄에 KEY=VALUE)", "Environment variables (KEY=VALUE per line)", "环境变量（每行一个 KEY=VALUE）"),
        AGENT_SAVE => ("저장", "Save", "保存"),
        AGENT_RESET => ("초기화", "Reset", "重置"),
        AGENT_EXPAND => ("인자·환경변수 편집 펼치기", "Expand launch overrides", "展开启动覆盖项"),
        AGENT_COLLAPSE => ("인자·환경변수 편집 접기", "Collapse launch overrides", "折叠启动覆盖项"),
        AGENT_SAVED => ("agents.toml에 저장했습니다. 다음 실행부터 적용됩니다.", "Saved to agents.toml. Applies from the next launch.", "已保存到 agents.toml。下次启动时应用。"),
        AGENT_ENV_BAD_LINE => ("{line}번째 줄: KEY=VALUE 형식이 아니거나 키가 비었습니다", "Line {line}: not KEY=VALUE or empty key", "第 {line} 行：不是 KEY=VALUE 格式或键为空"),
        AGENTS_OPEN_TOML => ("agents.toml 열기", "Open agents.toml", "打开 agents.toml"),
        AGENTS_ADD_SECTION_TITLE => ("프로바이더 추가", "Add providers", "添加提供商"),
        AGENTS_ADD_SECTION_DESC => ("PATH에서 감지한 도구와 지원 CLI 프리셋을 추가하거나, 커스텀 프로바이더를 직접 등록합니다.", "Add detected tools and curated CLI presets, or register a custom provider.", "添加已检测到的工具和精选 CLI 预设，或注册自定义提供商。"),
        AGENTS_SEARCH_PLACEHOLDER => ("프로바이더 검색 (예: grok, muse, aider)…", "Search providers (e.g. grok, muse, aider)…", "搜索提供商（例如 grok、muse、aider）…"),
        AGENTS_DETECTED_BADGE => ("감지됨", "Detected", "已检测"),
        AGENTS_ADD_BTN => ("추가", "Add", "添加"),
        AGENTS_ADDED_MSG => ("{name} 프로바이더를 추가했습니다.", "Added {name} provider.", "已添加 {name} 提供商。"),
        AGENTS_SHOW_ALL => ("모든 프리셋 보기 ({count}개)", "Show all presets ({count})", "显示所有预设（{count}）"),
        AGENTS_SHOW_LESS => ("접기", "Show fewer", "收起"),
        AGENTS_ALL_ADDED => ("지원 프리셋 프로바이더가 모두 추가되었습니다.", "All curated preset providers are already added.", "所有精选预设提供商均已添加。"),
        AGENTS_SEARCH_EMPTY => ("검색 조건에 맞는 프로바이더가 없습니다.", "No providers match your search.", "没有与搜索匹配的提供商。"),
        AGENTS_CUSTOM_BTN => ("+ 커스텀 프로바이더 추가", "+ Add custom provider", "+ 添加自定义提供商"),
        AGENTS_CUSTOM_TITLE => ("커스텀 프로바이더", "Custom provider", "自定义提供商"),
        AGENTS_CUSTOM_ID_LABEL => ("식별자 (소문자·숫자·하이픈)", "ID (lowercase letters, digits, hyphen)", "ID（小写字母、数字、连字符）"),
        AGENTS_CUSTOM_ID_PLACEHOLDER => ("예: my-agent", "e.g. my-agent", "例如 my-agent"),
        AGENTS_CUSTOM_NAME_LABEL => ("표시 이름", "Display name", "显示名称"),
        AGENTS_CUSTOM_NAME_PLACEHOLDER => ("예: My Agent", "e.g. My Agent", "例如 My Agent"),
        AGENTS_CUSTOM_CMD_PLACEHOLDER => ("예: my-agent --interactive", "e.g. my-agent --interactive", "例如 my-agent --interactive"),
        AGENTS_CUSTOM_EXISTS => ("이미 등록된 프로바이더입니다: {id}", "Provider already exists: {id}", "提供商已存在：{id}"),
        AGENTS_CUSTOM_BAD_ID => ("식별자는 영문 소문자·숫자·하이픈·밑줄만 사용할 수 있습니다.", "ID must use lowercase ASCII letters, digits, hyphens, or underscores.", "ID 必须仅使用小写 ASCII 字母、数字、连字符或下划线。"),
        YOLO_MODE_YOLO => ("자동 승인", "Auto-approve", "自动批准"),
        YOLO_MODE_MANUAL => ("매번 확인", "Ask every time", "每次都问"),
        SSH_TITLE => ("SSH 호스트 관리", "Manage SSH Hosts", "管理 SSH 主机"),
        SSH_DESC => ("자주 쓰는 원격 호스트를 등록해 두면 사이드바에서 한 번에 연결합니다. 주소·포트·SSH 키를 저장하고, 연결 전에 테스트할 수 있습니다.", "Register remote hosts to connect from the sidebar in one click. Saves address, port, and SSH key, and lets you test before connecting.", "注册远程主机，即可从侧边栏一键连接。保存地址、端口和 SSH 密钥，并可在连接前进行测试。"),
        SSH_IMPORT => ("~/.ssh/config 가져오기", "Import ~/.ssh/config", "导入 ~/.ssh/config"),
        SSH_DUPES_TITLE => ("같은 기기 중복 등록 {count}개", "{count} duplicate entries for the same machine", "{count} 个相同设备的重复条目"),
        SSH_DUPES_DESC => ("별칭·IP로 따로 등록됐지만 같은 기기입니다. 사이드바에는 이미 한 번만 보입니다. 먼저 등록한 항목만 남기고 지웁니다.", "Registered separately by alias or IP but they are the same machine. The sidebar already shows each once. Keeps the first entry and removes the rest.", "通过别名或 IP 分别注册，但实际上是同一台设备。侧边栏中每台设备已经只显示一次。将保留第一条条目并移除其余条目。"),
        SSH_DUPES_REMOVE => ("중복 정리", "Remove duplicates", "移除重复项"),
        SSH_OPEN_TOML => ("hosts.toml 열기", "Open hosts.toml", "打开 hosts.toml"),
        SSH_TEST => ("연결 테스트", "Test", "测试"),
        SSH_TESTING => ("연결 테스트 중…", "Testing connection…", "正在测试连接…"),
        SSH_CONNECT => ("연결", "Connect", "连接"),
        SSH_DISCONNECT => ("연결 해제", "Disconnect", "断开连接"),
        SSH_EDIT => ("편집", "Edit", "编辑"),
        SSH_REMOVE => ("SSH 제거", "Remove SSH", "移除 SSH"),
        SSH_REMOVE_DETAIL => ("이 컴퓨터의 SSH 호스트 목록에서 지웁니다.", "Removes it from this computer's SSH host list.", "将此主机从本机的 SSH 主机列表中移除。"),
        SSH_STATUS_CONNECTED => ("연결됨", "Connected", "已连接"),
        SSH_STATUS_DISCONNECTED => ("연결 안 됨", "Disconnected", "已断开连接"),
        SSH_STATUS_ERROR => ("오류", "Error", "错误"),
        SSH_ADD_TITLE => ("새 SSH 호스트 추가", "Add SSH Host", "添加 SSH 主机"),
        SSH_EDIT_TITLE => ("SSH 호스트 편집", "Edit SSH Host", "编辑 SSH 主机"),
        SSH_NAME_LABEL => ("표시 이름", "Label", "标签"),
        SSH_NAME_PLACEHOLDER => ("예: 집 맥미니", "e.g. Home Mac mini", "例如 家里的 Mac mini"),
        SSH_ADDRESS_LABEL => ("호스트 (user@host)", "Host (user@host)", "主机（user@host）"),
        SSH_ADDRESS_PLACEHOLDER => ("예: user@100.64.0.2 또는 ~/.ssh/config 별칭", "e.g. user@100.64.0.2 or ~/.ssh/config alias", "例如 user@100.64.0.2 或 ~/.ssh/config 别名"),
        SSH_PORT_LABEL => ("포트", "Port", "端口"),
        SSH_PORT_PLACEHOLDER => ("22", "22", "22"),
        SSH_KEY_LABEL => ("SSH 키 경로", "Identity file", "身份文件"),
        SSH_KEY_PLACEHOLDER => ("~/.ssh/id_ed25519", "~/.ssh/id_ed25519", "~/.ssh/id_ed25519"),
        SSH_ADD_SUBMIT => ("호스트 추가", "Add Host", "添加主机"),
        SSH_EDIT_SUBMIT => ("변경사항 저장", "Save Changes", "保存更改"),
        SSH_EDIT_CANCEL => ("취소", "Cancel", "取消"),
        SSH_ADDED => ("호스트를 추가했습니다: {label}", "Added host: {label}", "已添加主机：{label}"),
        SSH_UPDATED => ("호스트를 수정했습니다: {label}", "Updated host: {label}", "已更新主机：{label}"),
        SSH_DISCONNECTED_MSG => ("{label}: 연결을 해제했습니다.", "{label}: Disconnected.", "{label}：已断开连接。"),
        SSH_ERR_EMPTY_ADDRESS => ("접속 주소(예: user@host 또는 별칭)를 입력해 주세요.", "Please enter an SSH address (e.g. user@host or alias).", "请输入 SSH 地址（例如 user@host 或别名）。"),
        SSH_ERR_INVALID_ADDRESS => ("접속 주소 형식이 올바르지 않습니다. 공백이나 '-'로 시작하는 문자열은 쓸 수 없습니다.", "Invalid SSH address. Spaces or leading '-' are not allowed.", "SSH 地址无效。不允许包含空格或以“-”开头。"),
        SSH_ERR_INVALID_PORT => ("포트는 1에서 65535 사이의 숫자여야 합니다.", "Port must be a number between 1 and 65535.", "端口必须是 1 到 65535 之间的数字。"),
        SSH_ERR_INVALID_KEY => ("SSH 키 파일 경로가 올바르지 않습니다.", "Invalid SSH key file path.", "SSH 密钥文件路径无效。"),
        SSH_DISCOVERED_TITLE => ("발견된 기기 (Tailscale)", "Discovered Devices (Tailscale)", "已发现的设备（Tailscale）"),
        SSH_DISCOVERED_DESC => ("같은 Tailscale 네트워크의 온라인 Mac 기기입니다. Apple Silicon Mac을 한 번 눌러 추가할 수 있습니다.", "Online Macs on your Tailscale network. Add an Apple Silicon Mac in one click.", "Tailscale 网络中的在线 Mac。可一键添加 Apple Silicon Mac。"),
        SSH_DISCOVERED_ADD => ("+ 추가", "+ Add", "+ 添加"),
        SSH_DISCOVERED_ADDED => ("추가됨", "Added", "已添加"),
        SSH_REGISTER_BUTTON => ("이 기기 등록하기", "Register this device", "注册此设备"),
        SSH_KEYGEN_CONFIRM_PROMPT => ("기본 SSH 키(~/.ssh/id_ed25519)가 없습니다. 새 키를 만들고 원격 호스트에 등록할까요?", "No default SSH key (~/.ssh/id_ed25519) found. Generate a new key and register with the remote host?", "未找到默认 SSH 密钥（~/.ssh/id_ed25519）。要生成新密钥并向远程主机注册吗？"),
        SSH_KEYGEN_CONFIRM_YES => ("키 생성 후 등록", "Generate key & register", "生成密钥并注册"),
        SSH_KEYGEN_CANCEL => ("취소", "Cancel", "取消"),
        SSH_REGISTER_STARTED => ("{label}: 새 터미널 탭에서 ssh-copy-id를 실행했습니다. 원격 호스트 비밀번호를 1회 입력해 주세요.", "{label}: Launched ssh-copy-id in a new terminal tab. Enter the remote host password once.", "{label}：已在新终端标签页中启动 ssh-copy-id。请输入一次远程主机密码。"),
        SSH_AUTH_FAILED_GUIDE => ("{label}: SSH 키가 아직 등록되지 않았습니다 ({error}). '이 기기 등록하기'를 눌러 비밀번호 1회 입력으로 등록하세요.", "{label}: SSH key is not registered yet ({error}). Click 'Register this device' to set it up with a one-time password.", "{label}：SSH 密钥尚未注册（{error}）。点击“注册此设备”，使用一次性密码完成设置。"),
        SSH_AUTH_USER_HINT => (" 주소에 사용자를 안 적어 이 컴퓨터 계정 '{user}'로 접속했습니다. 원격 호스트 계정이 다르면 '편집'에서 주소를 '계정@{address}'로 바꾸세요(원격 터미널에서 whoami로 확인).", " No user in the address, so this computer's account '{user}' was used. If the remote host account differs, use 'Edit' to change the address to 'account@{address}' (check with whoami on the remote host).", " 地址中未指定用户，因此使用了本机账户“{user}”。如果远程主机账户不同，请使用“编辑”将地址改为“用户名@{address}”（可在远程主机上运行 whoami 确认）。"),
        SSH_CONN_REFUSED_GUIDE => ("{label}: 원격 로그인이 꺼져 있습니다. 상대 맥에서 시스템 설정 > 일반 > 공유 > 원격 로그인 켜기를 확인해 주세요.", "{label}: Remote Login is off. On the remote Mac, enable System Settings > General > Sharing > Remote Login.", "{label}：远程登录已关闭。请在远程 Mac 上启用 系统设置 > 通用 > 共享 > 远程登录。"),
        SSH_REMOTE_PROBE => ("원격 정보 확인", "Check remote", "检查远程端"),
        SSH_REMOTE_REFRESH => ("새로고침", "Refresh", "刷新"),
        SSH_REMOTE_CHECKING => ("원격 정보 확인 중…", "Checking remote…", "正在检查远程端…"),
        SSH_REMOTE_INSTALL => ("원격에 설치", "Install on remote", "安装到远程端"),
        SSH_REMOTE_UPDATE => ("업데이트", "Update", "更新"),
        SSH_REMOTE_INSTALLING => ("원격 설치 중…", "Installing…", "正在安装…"),
        SSH_REMOTE_LINE => ("원격: {os} · {version} · {state}", "Remote: {os} · {version} · {state}", "远程：{os} · {version} · {state}"),
        SSH_REMOTE_BIN => ("설치 위치: ~/.krill/bin", "Install location: ~/.krill/bin", "安装位置：~/.krill/bin"),
        SSH_REMOTE_UP_TO_DATE => ("최신", "Up to date", "已是最新"),
        SSH_REMOTE_UPDATE_AVAILABLE => ("업데이트 가능 (로컬 {local})", "Update available (local {local})", "有可用更新（本地 {local}）"),
        SSH_REMOTE_NOT_INSTALLED => ("krill 미설치", "krill not installed", "未安装 krill"),
        SSH_REMOTE_UNKNOWN_VERSION => ("버전 알 수 없음", "Unknown version", "版本未知"),
        SSH_REMOTE_UNSUPPORTED => ("미지원 원격 ({os})", "Unsupported remote ({os})", "不支持的远程端（{os}）"),
        SSH_REMOTE_LINGER_WARN => ("Linux systemd linger가 꺼져 있어 SSH 연결이 닫히면 백그라운드 세션이 종료될 수 있습니다.", "Linux systemd linger is disabled; background sessions may stop when the last SSH login closes.", "Linux 的 systemd linger 已禁用；最后一个 SSH 登录关闭后，后台会话可能会停止。"),
        SSH_REMOTE_LINGER_COPY => ("명령 복사", "Copy command", "复制命令"),
        SSH_REMOTE_WINDOWS => ("원격: {os} · {version} · 업데이트는 그 PC에서", "Remote: {os} · {version} · Update on that PC", "远程：{os} · {version} · 在该电脑上更新"),
        SSH_REMOTE_PROBE_FAILED => ("원격 정보를 가져오지 못했습니다: {error}", "Could not fetch remote info: {error}", "无法获取远程信息：{error}"),
        SSH_REMOTE_INSTALL_OK => ("{label}: 원격 설치 완료 ({version})", "{label}: Remote install complete ({version})", "{label}：远程安装完成（{version}）"),
        SSH_REMOTE_DONE => ("설치 완료 ({version})", "Installed ({version})", "已安装（{version}）"),        SSH_REMOTE_INSTALL_FAILED => ("{label}: 원격 설치 실패 — {guide}", "{label}: Remote install failed — {guide}", "{label}：远程安装失败 — {guide}"),
        SSH_REMOTE_GUIDE_AUTH => ("SSH 키가 등록되지 않았거나 호스트 키가 바뀌었습니다. '이 기기 등록하기'로 키를 등록하거나 ~/.ssh/known_hosts를 확인해 주세요. ({error})", "SSH key is not registered or the host key changed. Register with 'Register this device' or check ~/.ssh/known_hosts. ({error})", "SSH 密钥尚未注册或主机密钥已更改。请点击“注册此设备”，或检查 ~/.ssh/known_hosts。（{error}）"),
        SSH_REMOTE_GUIDE_PERMISSION => ("원격 쓰기 권한이 없습니다. 원격에서 ~/.krill 디렉터리 권한을 확인해 주세요. ({error})", "No write permission on the remote. Check the ~/.krill directory permissions there. ({error})", "远程端没有写入权限。请检查该远程端上的 ~/.krill 目录权限。（{error}）"),
        SSH_REMOTE_GUIDE_NETWORK => ("네트워크 오류입니다. 원격 호스트 주소·포트와 네트워크 연결을 확인한 뒤 다시 시도해 주세요. ({error})", "Network error. Check the remote address, port, and connection, then retry. ({error})", "网络错误。请检查远程地址、端口和连接，然后重试。（{error}）"),
        SSH_REMOTE_GUIDE_DISK => ("원격 디스크가 부족합니다. 여유 공간을 확보한 뒤 다시 시도해 주세요. ({error})", "The remote disk is full. Free up space and retry. ({error})", "远程磁盘已满。请释放空间后重试。（{error}）"),
        SSH_REMOTE_GUIDE_UNSUPPORTED => ("이 원격({os})은 아직 지원하지 않습니다. macOS 원격에만 설치할 수 있습니다.", "This remote ({os}) is not supported yet. Only macOS remotes can be managed.", "尚不支持此远程端（{os}）。目前只能管理 macOS 远程端。"),
        SSH_REMOTE_GUIDE_ARCH => ("로컬 바이너리를 이 원격 아키텍처에서 실행할 수 없습니다 ({os}). 같은 아키텍처의 맥에서 시도해 주세요.", "Local binaries cannot run on this remote architecture ({os}). Try from a Mac with the same architecture.", "本地二进制文件无法在此远程架构（{os}）上运行。请从具有相同架构的 Mac 上重试。"),
        SSH_REMOTE_GUIDE_BOOTSTRAP => ("원격 데몬을 시작하지 못했습니다. 원격 맥에 로그인된 상태에서 다시 시도하거나, 원격에서 'launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/dev.krill.app.holder.plist'를 직접 실행해 보세요. ({error})", "Could not start the remote daemon. Retry while logged in on the remote Mac, or run 'launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/dev.krill.app.holder.plist' there. ({error})", "无法启动远程守护进程。请在已登录远程 Mac 的情况下重试，或在该 Mac 上运行“launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/dev.krill.app.holder.plist”。（{error}）"),
        SSH_REMOTE_GUIDE_OTHER => ("원격 설치 중 오류가 발생했습니다: {error}", "Remote install failed: {error}", "远程安装失败：{error}"),
        SSH_REMOTE_RUNTIME_MISSING => ("로컬 krill 바이너리를 찾을 수 없어 원격에 설치할 수 없습니다.", "Local krill binaries not found, cannot install on the remote.", "找不到本地 krill 二进制文件，无法安装到远程端。"),
        QUICK_COMMANDS_COUNT => ("{count}개", "{count} saved", "已保存 {count} 个"),
        SHORTCUTS_DESC => ("Krill 단축키가 터미널보다 우선합니다. vim, tmux에서 같은 키를 쓰면 바꾸거나 끄세요.", "Krill shortcuts take precedence over the terminal. If vim or tmux needs the same key, change or disable it here.", "Krill 快捷键优先于终端。如果 vim 或 tmux 需要相同的按键，请在此更改或禁用。"),
        RESOURCES_TITLE => ("개인정보 · 기록", "Privacy & History", "隐私与历史记录"),
        TAB_APPEARANCE => ("모양", "Appearance", "外观"),
        TAB_APPEARANCE_DESC => ("언어, 테마, 화면 배율과 터미널 글꼴을 설정합니다.", "Set language, theme, UI scale, and terminal font.", "设置语言、主题、界面缩放和终端字体。"),
        TAB_PLUGINS => ("플러그인", "Plugins", "插件"),
        TAB_PLUGINS_DESC => ("커뮤니티 테마, 번역, 단축키, 빠른 명령과 스킬 플러그인을 설치하고 관리합니다.", "Install and manage community theme, translation, shortcut, quick command, and skill plugins.", "安装并管理社区主题、翻译、快捷键、快捷命令和技能插件。"),
        PLUGINS_MASTER_TITLE => ("플러그인 시스템", "Plugin system", "插件系统"),
        PLUGINS_MASTER_DESC => ("끄면 설치된 모든 플러그인의 테마, 번역, 명령과 단축키가 즉시 중단됩니다.", "When off, all installed plugin themes, translations, commands, and shortcuts stop immediately.", "关闭后，所有已安装插件的主题、翻译、命令和快捷键将立即停用。"),
        PLUGINS_INSTALL_TITLE => ("플러그인 설치", "Install plugin", "安装插件"),
        PLUGINS_INSTALL_DESC => ("로컬 폴더 경로 또는 Git 저장소 URL(선택: 태그/브랜치)을 입력해 설치 전 검증과 동의를 거칩니다.", "Enter a local folder path or Git repository URL (optional tag/branch) to inspect and approve before enabling.", "输入本地文件夹路径或 Git 仓库 URL（可选标签/分支），在启用前进行检查和批准。"),
        PLUGINS_SOURCE_PLACEHOLDER => ("/경로/플러그인 또는 https://github.com/owner/repo.git", "/path/to/plugin or https://github.com/owner/repo.git", "/path/to/plugin 或 https://github.com/owner/repo.git"),
        PLUGINS_REF_PLACEHOLDER => ("선택: 태그 또는 브랜치 (예: v1.0.0)", "Optional tag or branch (e.g. v1.0.0)", "可选的标签或分支（例如 v1.0.0）"),
        PLUGINS_INSPECT_BTN => ("검토하기", "Inspect", "检查"),
        PLUGINS_INSTALL_APPROVE_BTN => ("승인 후 설치", "Approve & install", "批准并安装"),
        PLUGINS_INSTALL_DATA_BTN => ("설치 및 활성화", "Install & enable", "安装并启用"),
        PLUGINS_CANCEL_BTN => ("취소", "Cancel", "取消"),
        PLUGINS_RELOAD_BTN => ("다시 불러오기", "Reload", "重新加载"),
        PLUGINS_ENABLE_BTN => ("켜기", "Enable", "启用"),
        PLUGINS_APPROVE_ENABLE_BTN => ("권한 승인 및 켜기", "Approve & enable", "批准并启用"),
        PLUGINS_DISABLE_BTN => ("끄기", "Disable", "禁用"),
        PLUGINS_ROLLBACK_BTN => ("이전 버전 복원", "Rollback", "回滚"),
        PLUGINS_REMOVE_BTN => ("삭제", "Remove", "移除"),
        PLUGINS_INSTALLED_TITLE => ("설치된 플러그인 ({count})", "Installed plugins ({count})", "已安装的插件（{count}）"),
        PLUGINS_EMPTY => ("설치된 플러그인이 없습니다. 위에서 로컬 폴더나 Git URL로 첫 플러그인을 설치해 보세요.", "No plugins installed yet. Install one from a local folder or Git URL above.", "尚未安装插件。请从上方本地文件夹或 Git URL 安装。"),
        PLUGINS_CONSENT_TITLE => ("플러그인 승인 검토 (보안 표면)", "Plugin approval review (Security surface)", "插件审批审查（安全暴露面）"),
        PLUGINS_CONSENT_DECL_WARN => ("이 플러그인은 선언적 명령, 단축키, 빠른 명령 또는 상태바 항목을 추가합니다. 내용을 확인한 뒤 승인하세요.", "This plugin adds declarative commands, shortcuts, quick commands, or status bar items. Review before approving.", "此插件会添加声明式命令、快捷键、快捷命令或状态栏项。批准前请先检查。"),
        PLUGINS_CONSENT_DATA_INFO => ("이 플러그인은 코드 실행이 없는 정적 데이터(테마, 번역, 프리셋, 스킬)만 포함합니다.", "This plugin contains static data only (themes, translations, presets, skills) with no code execution.", "此插件仅包含静态数据（主题、翻译、预设、技能），不会执行代码。"),
        PLUGINS_TRUST_LOCAL => ("로컬 설치", "Local", "本地"),
        PLUGINS_TRUST_DEV => ("개발 폴더", "Dev", "开发"),
        PLUGINS_TRUST_GIT => ("미검증 Git", "Unverified Git", "未验证的 Git"),
        PLUGINS_TRUST_OFFICIAL => ("공식", "Official", "官方"),
        PLUGINS_TIER_DATA => ("data (정적 데이터)", "data (static)", "数据（静态）"),
        PLUGINS_TIER_DECL => ("declarative (선언적)", "declarative", "声明式"),
        PLUGINS_STATUS_ACTIVE => ("활성", "Active", "当前"),
        PLUGINS_STATUS_PENDING => ("승인 대기", "Pending approval", "等待批准"),
        PLUGINS_STATUS_DISABLED => ("비활성", "Disabled", "已禁用"),
        PLUGINS_STATUS_ERROR => ("로드 오류 (격리됨)", "Load error (isolated)", "加载错误（已隔离）"),
        PLUGINS_CONFLICTS_TITLE => ("단축키 충돌 ({count}건 격리됨)", "Shortcut conflicts ({count} isolated)", "快捷键冲突（已隔离 {count} 个）"),
        PLUGINS_LOGS_TITLE => ("최근 플러그인 감사·오류 로그", "Recent plugin audit & error logs", "最近的插件审计与错误日志"),
        PLUGINS_APP_THEMES_SECTION => ("커뮤니티 플러그인 앱 테마", "Community plugin app themes", "社区插件应用主题"),
        PLUGINS_TERM_THEMES_SECTION => ("커뮤니티 플러그인 터미널 테마", "Community plugin terminal themes", "社区插件终端主题"),
        PLUGINS_LANG_PACK_TITLE => ("플러그인 번역 팩", "Plugin language pack", "插件语言包"),
        PLUGINS_LANG_PACK_NONE => ("사용 안 함 (내장 한국어/영어/중국어)", "None (built-in ko/en/zh)", "无（内置韩语/英语/中文）"),
        PLUGINS_UNSUPPORTED_DAEMON => ("실행 중인 데몬이 플러그인 IPC(KFE1)를 지원하지 않습니다. Krill을 다시 시작하거나 업데이트하세요.", "Running daemon does not support plugin IPC (KFE1). Restart or update Krill.", "正在运行的守护进程不支持插件 IPC（KFE1）。请重启或更新 Krill。"),
        TAB_REMOTE => ("원격", "Remote", "远程"),
        TAB_REMOTE_DESC => ("이 컴퓨터와 다른 컴퓨터의 원격 접속 및 SSH 호스트를 관리합니다.", "Manage incoming access to this computer and outgoing SSH or remote machine connections.", "管理对本机的入站访问，以及出站的 SSH 或远程设备连接。"),
        TAB_SYSTEM => ("시스템", "System", "系统"),
        TAB_UPDATES => ("업데이트", "Updates", "更新"),
        TAB_UPDATES_DESC => ("새 버전을 확인하고 릴리스별 변경 사항을 봅니다.", "Check for new versions and see what changed in each release.", "检查新版本，并查看每个版本的变更内容。"),
        TAB_SYSTEM_DESC => ("알림, 잠자기 방지, 오류 보고와 세션 기록을 관리합니다.", "Manage notifications, keep awake, error reports, and session history.", "管理通知、保持唤醒、错误报告和会话历史记录。"),
        TAB_PROJECT => ("프로젝트 설정", "Project settings", "项目设置"),
        TAB_PROJECT_DESC => ("프로젝트별 워크트리 위치, 공유 파일, 자동 실행 스크립트와 예약 작업을 관리합니다.", "Manage per-project worktree location, shared files, auto-run scripts, and schedules.", "管理各项目的工作树位置、共享文件、自动运行脚本和计划。"),
        TAB_QUICK_COMMANDS => ("빠른 명령", "Quick commands", "快捷命令"),
        TAB_QUICK_COMMANDS_DESC => ("저장한 명령과 프롬프트를 추가하고 고칩니다.", "Add and edit saved commands and prompts.", "添加和编辑已保存的命令与提示词。"),
        TAB_DISK => ("디스크 용량", "Disk usage", "磁盘使用情况"),
        INSTALL_ENTRY_DESC => ("AI CLI, 개발 도구, 셸 별칭을 설치합니다.", "Install AI CLIs, developer tools, and shell aliases.", "安装 AI CLI、开发工具和 shell 别名。"),
        TAB_DISK_DESC => ("워크트리가 쓰는 디스크 용량을 확인하고 정리합니다.", "Review and clean up disk space used by worktrees.", "查看并清理工作树占用的磁盘空间。"),
        DISK_OPEN => ("열기", "Open", "打开"),
        TAB_FEEDBACK => ("피드백 보내기", "Send feedback", "发送反馈"),
        TAB_FEEDBACK_DESC => ("불편한 점이나 바라는 기능을 적어 주세요. 적은 글과 Krill 버전, OS만 개발자에게 보냅니다.", "Tell us what bothers you or what you want. Only your message, the Krill version, and your OS are sent to the developer.", "告诉我们有哪些困扰或期望的功能。只会将你的消息、Krill 版本和操作系统发送给开发者。"),
        FEEDBACK_PLACEHOLDER => ("예: 창을 나누면 커서가 사라져요.", "e.g. The cursor disappears when I split a pane.", "例如：拆分窗格后光标消失了。"),
        FEEDBACK_SEND => ("보내기", "Send", "发送"),
        FEEDBACK_SENT => ("보냈습니다. 고맙습니다.", "Sent. Thank you.", "已发送。谢谢。"),
        FEEDBACK_FAILED => ("보내지 못했습니다. 인터넷 연결을 확인하고 다시 보내 주세요.", "Couldn't send. Check your internet connection and try again.", "无法发送。请检查网络连接后重试。"),
        IMPORTED_TERMINAL_THEMES => ("가져온 터미널 테마", "Imported terminal themes", "已导入的终端主题"),
        SKILLS_TITLE => ("내장 에이전트 스킬 레지스트리 (Claude · Codex · Antigravity · OpenCode · Cursor)", "Built-in Agent Skills Registry (Claude · Codex · Antigravity · OpenCode · Cursor)", "内置智能体技能注册表（Claude · Codex · Antigravity · OpenCode · Cursor）"),
        SKILLS_INSTALLED => ("설치 완료: {path}", "Installed: {path}", "已安装：{path}"),
        HOOK_INSTALL => ("훅 설치", "Install hook", "安装钩子"),
        HOOK_INSTALL_TIP => ("훅 설치 명령: {cmd}", "Hook install command: {cmd}", "钩子安装命令：{cmd}"),
        HOOK_QUEUED => ("터미널에서 훅 설치를 예약했습니다", "Hook install queued in terminal", "已在终端中排队安装钩子"),
        HOOK_INSTALL_FAILED => ("훅 설치 실패: {error}", "Hook install failed: {error}", "钩子安装失败：{error}"),
        AUTO_SETUP_ALL_TITLE => ("원클릭 에이전트, 스킬, CLI 자동 설정", "One-Click Agent, Skill & CLI Setup", "一键设置智能体、技能与 CLI"),
        AUTO_SETUP_ALL_DESC => ("상태 감지, 내장 스킬 3종, krill 명령어 연결을 한 번에 끝냅니다.", "Sets up status detection, all 3 built-in skills, and the krill command in one click.", "一键设置状态检测、全部 3 个内置技能和 krill 命令。"),
        AUTO_SETUP_ALL_BTN => ("모두 자동 설정", "Auto-setup all", "全部自动设置"),
        INSTALL_IN_TERMINAL => ("터미널에서 설치", "Install in terminal", "在终端中安装"),
        FONT_SIZE => ("글꼴 크기", "Font size", "字体大小"),
        FONT_RESET => ("{size}pt", "{size}pt", "{size}pt"),
        ALERT_SOUND => ("알림 사운드", "Alert sound", "提示音"),
        WINDOW_5H => ("5시간", "5h", "5 小时"),
        WINDOW_MONTHLY => ("월간", "Monthly", "每月"),
        METER_EXTRA_USAGE => ("추가 사용량", "Extra usage", "额外用量"),
        METER_CREDITS => ("크레딧", "Credits", "积分"),
        METER_RESET_CREDITS => ("한도 초기화 크레딧", "Reset credits", "重置额度"),
        METER_RESET_CREDIT_EXPIRY => ("초기화 사용권 {count}회 만료", "Reset credit expiry ({count})", "重置额度到期（{count}）"),
        METER_EXPIRY_UNKNOWN => ("만료 시각 미제공", "Expiry not provided", "未提供到期时间"),
        METER_EXPIRED => ("만료됨 · {time}", "Expired · {time}", "已过期 · {time}"),
        METER_CODE_REVIEW => ("코드 리뷰", "Code review", "代码审查"),
        ACCOUNT_INPUT_HELD => ("계정 전환이 끝날 때까지 입력을 보관합니다. 전환을 취소하고 원본 계정에서 계속할 수도 있습니다.", "Input is held until the account switch completes. You can cancel the switch and continue on the original account.", "在账户切换完成前，输入会被暂存。你可以取消切换并继续使用原账户。"),
        ACCOUNT_CONTINUE_ORIGINAL => ("원본 계정에서 계속 · 보관 입력 전송", "Continue on original · send held input", "在原账户中继续 · 发送暂存输入"),
        ACCOUNT_SESSION_SWITCHING => ("실행 중인 대화를 전환하는 중…", "Switching running conversations…", "正在切换运行中的对话…"),
        WINDOW_7D => ("7일", "7d", "7 天"),
        DEFAULT_AGENT_TITLE => ("기본 에이전트", "Default agent", "默认智能体"),
        DEFAULT_VIEW_MODE_TITLE => ("에이전트 세션 기본 보기", "Default agent session view", "默认智能体会话视图"),
        DEFAULT_VIEW_MODE_DESC => ("채팅 UI를 고르면 에이전트 세션이 채팅 화면으로 열립니다. 칸 위쪽 버튼으로 언제든 바꿉니다.", "Choose Chat UI to open agent sessions in the chat view. Switch anytime from the pane header.", "选择“对话界面”，智能体会话将以对话视图打开。可随时从窗格标题栏切换。"),
        DEFAULT_VIEW_MODE_TERMINAL => ("터미널", "Terminal", "终端"),
        DEFAULT_VIEW_MODE_CHAT => ("채팅 UI", "Chat UI", "聊天界面"),
        CHAT_AUTO_CONTINUE_TITLE => ("한도 리셋 후 채팅 자동 재개", "Auto-continue chat after rate-limit reset", "限额重置后自动继续对话"),
        CHAT_AUTO_CONTINUE_DESC => ("채팅이 사용량 한도에 걸리고 24시간 안의 리셋 시각을 알면, 리셋 직후 이어서 진행하라는 메시지를 한 번 보냅니다.", "When a chat hits a usage limit with a reset within 24 hours, sends one message to continue right after the reset.", "当对话达到用量限制且重置时间在 24 小时内时，将在重置后立即发送一条消息以继续。"),
        RESUME_WORK_ON_RESTART_TITLE => ("재시작 후 중단된 작업 자동 재개", "Resume work on restart", "重启后继续工作"),
        RESUME_WORK_ON_RESTART_DESC => ("재부팅이나 데몬 크래시로 터미널 워커가 끊어지면 저장된 에이전트 대화를 한 번 자동으로 이어갑니다.", "Automatically resumes a terminal worker's saved agent conversation once if a reboot or daemon crash cuts its terminal.", "如果重启或守护进程崩溃中断了终端工作者，将在其终端中自动恢复已保存的智能体对话一次。"),
        PROMPT_CACHE_TIMER_TITLE => ("프롬프트 캐시 타이머", "Prompt cache timer", "提示缓存定时器"),
        PROMPT_CACHE_TIMER_DESC => ("턴 완료 후 프롬프트 캐시 만료까지 남은 시간을 채팅 입력창에 표시합니다. 기본 TTL은 5분입니다.", "Shows a countdown in the chat composer until the prompt cache expires after a turn. Default TTL is 5 minutes.", "在对话输入框中显示本轮结束后提示词缓存过期前的倒计时。默认 TTL 为 5 分钟。"),
        BOT_QUEUE_FOLLOW_UPS_TITLE => ("봇 작업 중 후속 메시지 대기열에 넣기", "Queue follow-ups while a bot works", "机器人工作时将后续消息排队"),
        BOT_QUEUE_FOLLOW_UPS_DESC => ("켜면 봇이 현재 작업을 마친 뒤 후속 메시지를 보냅니다. 끄면 다음 단계에서 바로 반영합니다. 터미널 없이 도는 봇의 홈 채팅에는 항상 바로 보냅니다.", "Wait until the bot finishes. When off, it reads follow-ups at its next step. Home chats of bots without a terminal always send right away.", "开启后，机器人在完成当前工作后发送后续消息；关闭后，会在下一步立即读取后续消息。没有终端的机器人的主页聊天始终会立即发送。"),
        YOLO_TITLE => ("에이전트 자동 승인 (YOLO 모드)", "Auto-approve (YOLO mode)", "自动批准（YOLO 模式）"),
        YOLO_DESC => ("켜면 파일 수정, 명령 실행 전에 묻지 않습니다. 원치 않는 변경이 생길 수 있습니다.", "When on, agents edit files and run commands without asking. Unwanted changes can happen.", "启用后，智能体无需询问即可编辑文件和运行命令。可能会发生意外更改。"),
        SECTION_AGENT_SAFETY => ("권한과 안전", "Permissions and safety", "权限与安全"),
        AGENT_DEFAULT_BADGE => ("기본", "Default", "默认"),
        AGENT_SET_DEFAULT => ("{name} 기본 에이전트로 지정", "Set {name} as the default agent", "将 {name} 设为默认智能体"),
        AGENT_INSTALL_QUEUED => ("{name} 설치를 터미널에서 예약했습니다", "{name} install queued in terminal", "已在终端中排队安装 {name}"),
        AGENT_HOOKS_TITLE => ("에이전트 상태 감지 훅", "Agent status hooks", "智能体状态钩子"),
        AGENT_HOOKS_DESC => ("작업 중, 입력 대기, 완료 상태와 알림을 보여 줍니다. 끄면 Krill이 넣은 훅을 되돌립니다.", "Shows working, waiting and done states and notifies you. Turning it off removes the hooks Krill added.", "显示工作中、等待中和已完成状态并通知你。关闭后会移除 Krill 添加的钩子。"),
        PROFILES_COUNT => ("프로필 {count}개", "{count} profile(s)", "{count} 个配置"),
        RECORDING_TITLE => ("세션 히스토리 기록", "Session history recording", "会话历史记录"),
        ERROR_REPORTS_TITLE => ("오류 보고 보내기", "Send error reports", "发送错误报告"),
        ERROR_REPORTS_DESC => ("켜면 이후 발생한 오류 코드·Krill 소스 위치·버전·OS 정보와 응답 지연 구간을 서버에 보냅니다. macOS 크래시에서는 예외·신호 종류만 추출합니다. 프롬프트·터미널 출력·계정 정보·원본 로그는 보내지 않습니다. 끄면 전송 대기 항목을 지웁니다.", "When enabled, sends new error codes, Krill source locations, version and OS information, and responsiveness buckets. macOS crash reports contribute only exception and signal types. Prompts, terminal output, account information, and raw logs are excluded. Turning this off clears pending reports.", "启用后，会发送新的错误代码、Krill 源代码位置、版本和操作系统信息，以及响应速度分组。macOS 崩溃报告仅提供异常和信号类型。提示词、终端输出、账户信息和原始日志不会包含在内。关闭后会清除待发送的报告。"),
        ERROR_REPORTS_ON => ("켜짐 · 전송 대기 {count}건", "On · {count} pending reports", "开启 · {count} 份待发送报告"),
        ERROR_REPORTS_OFF => ("꺼짐 · 오류 보고를 보내지 않습니다", "Off · No error reports are sent", "关闭 · 不发送错误报告"),
        ERROR_REPORTS_SAVING => ("오류 보고 설정 저장 중…", "Saving error reporting setting…", "正在保存错误报告设置…"),
        ERROR_REPORTS_VETO => ("{variable} 설정으로 오류 보고가 중지되어 있습니다", "Error reporting is stopped by {variable}", "错误报告已被 {variable} 停止"),
        ERROR_REPORTS_FAILED => ("오류 보고 설정을 확인하거나 저장하지 못했습니다. 다시 시도해 주세요.", "Could not read or save the error reporting setting. Please try again.", "无法读取或保存错误报告设置。请重试。"),
        RECORDING_UPDATE_NEEDED => ("데몬 업데이트 필요 — 기록 일시정지가 지원되지 않습니다", "Daemon update needed — history pause is not supported", "需要更新守护进程 — 不支持暂停历史记录"),
        RECORDING_DELETE_TITLE => ("저장된 히스토리 지금 삭제", "Delete saved history now", "立即删除已保存的历史记录"),
        RECORDING_DELETE_NOW => ("지금 삭제", "Delete now", "立即删除"),
        RECORDING_CLEAR_FAILED => ("기록을 지우지 못했습니다: {error}", "Could not clear history: {error}", "无法清除历史记录：{error}"),
        RECORDING_SET_FAILED => ("기록 설정을 바꾸지 못했습니다: {error}", "Could not change the recording setting: {error}", "无法更改记录设置：{error}"),
        RECORDING_DELETED => ("기록 삭제 완료", "History cleared", "历史记录已清除"),
        RECORDING_DELETING => ("기록 삭제 중…", "Clearing history…", "正在清除历史记录…"),
        RECORDING_DELETE_UNAVAILABLE => ("데몬 미연결 — 기록을 지우지 못했습니다", "Daemon unavailable — history not cleared", "守护进程不可用 — 历史记录未清除"),
        SEARCH_HINT_CMD_F => (platform_text!("⌘F", "Ctrl+Shift+F"), platform_text!("⌘F", "Ctrl+Shift+F"), platform_text!("⌘F", "Ctrl+Shift+F")),
        ORCH_TASK_STATUS_PENDING => ("대기", "Pending", "等待中"),
        ORCH_TASK_STATUS_READY => ("준비", "Ready", "就绪"),
        ORCH_TASK_STATUS_DISPATCHED => ("실행 중", "Running", "运行中"),
        ORCH_TASK_STATUS_COMPLETED => ("완료", "Completed", "已完成"),
        ORCH_TASK_STATUS_FAILED => ("실패", "Failed", "失败"),
        ORCH_TASK_STATUS_BLOCKED => ("막힘", "Blocked", "受阻"),
        ORCH_TASK_DEPS => ("의존 {deps}", "deps {deps}", "依赖 {deps}"),
        ORCH_TASK_LINE => ("[{run}] {id} · {title} · {status}", "[{run}] {id} · {title} · {status}", "[{run}] {id} · {title} · {status}"),
        CONFIRM_AGAIN => ("다시 눌러 확인", "Click again to confirm", "再次点击以确认"),
        THEME_DESC => (
            platform_text!("시스템은 macOS 설정을 따릅니다.", "시스템은 OS 설정을 따릅니다."),
            platform_text!("System follows macOS.", "System follows your OS."),
            platform_text!("系统会跟随 macOS。", "系统会跟随操作系统。"),
        ),
        FONT_SIZE_DESC => (platform_text!("터미널에서 ⌘= / ⌘- / ⌘0", "터미널에서 Ctrl+= / Ctrl+- / Ctrl+0"), platform_text!("In the terminal: ⌘= / ⌘- / ⌘0", "In the terminal: Ctrl+= / Ctrl+- / Ctrl+0"), platform_text!("在终端中：⌘= / ⌘- / ⌘0", "在终端中：Ctrl+= / Ctrl+- / Ctrl+0")),
        TERMINAL_FONT => ("글꼴", "Font family", "字体"),
        TERMINAL_FONT_DESC => ("고정폭 글꼴만 나옵니다.", "Only monospace fonts are listed.", "仅列出等宽字体。"),
        TERMINAL_FONT_FALLBACK => ("“{requested}”은(는) 고정폭으로 쓸 수 없어 “{effective}”(으)로 표시합니다.", "“{requested}” is not a usable monospace font, so the terminal shows “{effective}” instead.", "“{requested}”不是可用的等宽字体，因此终端改用“{effective}”显示。"),
        TERMINAL_FONT_WEIGHT => ("일반 굵기", "Font weight", "字体粗细"),
        TERMINAL_FONT_WEIGHT_DESC => ("터미널 기본 글자 굵기 (100–900).", "Normal terminal text weight (100–900).", "终端常规文字的粗细（100–900）。"),
        TERMINAL_FONT_WEIGHT_BOLD => ("굵은 글씨 굵기", "Bold weight", "粗体粗细"),
        TERMINAL_FONT_WEIGHT_BOLD_DESC => ("굵게 표시되는 터미널 글자 굵기 (100–900).", "Bold terminal text weight (100–900).", "终端粗体文字的粗细（100–900）。"),
        TERMINAL_LINE_HEIGHT => ("줄 높이", "Line height", "行高"),
        TERMINAL_LINE_HEIGHT_DESC => ("글자 메트릭 기준 줄 높이 배율 (0.8–2.0).", "Line height multiplier over font metrics (0.8–2.0).", "相对于字体度量的行高倍数（0.8–2.0）。"),
        TERMINAL_CELL_WIDTH => ("칸 너비", "Cell width", "单元格宽度"),
        TERMINAL_CELL_WIDTH_DESC => ("셀 가로 폭 배율 (0.8–2.0, 글자 가운데 정렬).", "Horizontal cell width multiplier (0.8–2.0, centered glyphs).", "水平单元格宽度倍数（0.8–2.0，字形居中）。"),
        TERMINAL_SCROLL_SPEED => ("스크롤 속도", "Scroll speed", "滚动速度"),
        TERMINAL_SCROLL_SPEED_DESC => ("터미널 마우스·트랙패드 스크롤 배율 (0.25–5.0).", "Terminal mouse/trackpad scroll multiplier (0.25–5.0).", "终端鼠标/触控板滚动倍数（0.25–5.0）。"),
        TERMINAL_FONT_LIGATURES => ("프로그래밍 합자", "Font ligatures", "字体连字"),
        TERMINAL_FONT_LIGATURES_DESC => ("->, !== 같은 프로그래밍 합자를 켭니다. 커서와 선택 경계에서는 자동으로 분리됩니다.", "Enable programming ligatures (e.g. ->, !==). Breaks cleanly at cursor and selection boundaries.", "启用编程连字（例如 ->、!==）。在光标和选区边界处会正确断开。"),
        WINDOW_STYLE => ("창 스타일", "Window style", "窗口样式"),
        WINDOW_STYLE_DESC => (
            platform_text!(
                "반투명 애플 글래스 질감과 상단 광택을 적용합니다. 단색 화면을 원하면 클래식을 선택하세요.",
                "반투명 글래스 질감 또는 불투명 클래식 단색 화면을 고릅니다."
            ),
            platform_text!(
                "Apply translucent Apple-style glass surfaces and specular highlights. Choose Classic for solid chrome.",
                "Choose translucent glass surfaces or opaque classic solid surfaces."
            ),
            platform_text!("应用半透明的 Apple 风格玻璃界面和高光效果。选择“经典”可使用纯色界面。", "选择半透明玻璃界面或不透明的经典纯色界面。"),
        ),
        WINDOW_STYLE_GLASS => ("글래스", "Glass", "玻璃"),
        WINDOW_STYLE_CLASSIC => ("클래식", "Classic", "经典"),
        WINDOW_BLUR => ("창 배경 흐림", "Window blur", "窗口模糊"),
        WINDOW_BLUR_DESC => ("반투명 터미널 배경 뒤에 창 흐림 효과를 적용합니다.", "Apply native window background blur behind translucent terminals.", "在半透明终端后方应用原生窗口背景模糊。"),
        UNFOCUSED_PANE_VEIL => ("비활성 칸 가림막", "Unfocused pane veil", "非聚焦窗格遮罩"),
        UNFOCUSED_PANE_VEIL_DESC => ("분할 화면에서 선택되지 않은 칸을 배경색으로 은은히 덮습니다 (0–80%).", "Dim unfocused split panes with the terminal background color (0–80%).", "使用终端背景色淡化未聚焦的拆分窗格（0–80%）。"),
        REMOTE_PREDICTIVE_ECHO => ("원격 예측 로컬 에코", "Remote predictive local echo", "远程预测性本地回显"),
        REMOTE_PREDICTIVE_ECHO_DESC => ("지연이 있는 SSH·원격 터미널에서 입력 글자를 먼저 표시하고 원격 응답과 맞춥니다. 비밀번호 입력과 전체 화면 앱에서는 자동으로 꺼집니다.", "Display typed ASCII characters optimistically on high-latency remote terminals and reconcile with remote output. Automatically suppressed on password prompts and full-screen apps.", "在高延迟远程终端中先行显示输入的 ASCII 字符，并与远程输出核对。在密码提示和全屏应用中会自动禁用。"),
        REMOTE_PREDICTIVE_ECHO_OFF => ("끄기", "Off", "关闭"),
        REMOTE_PREDICTIVE_ECHO_AUTO => ("자동", "Auto", "自动"),
        REMOTE_PREDICTIVE_ECHO_ALWAYS => ("항상", "Always", "始终"),
        REMOTE_PREDICTIVE_ECHO_STYLE => ("예측 에코 표시 스타일", "Predictive echo indicator", "预测回显指示样式"),
        REMOTE_PREDICTIVE_ECHO_STYLE_DESC => ("원격 응답 전 예측 글자를 구분하는 방식을 고릅니다.", "Choose how unconfirmed predicted characters are visually marked.", "选择未确认的预测字符的视觉标记方式。"),
        REMOTE_PREDICTIVE_ECHO_STYLE_UNDERLINE => ("밑줄", "Underline", "下划线"),
        REMOTE_PREDICTIVE_ECHO_STYLE_DIM => ("흐리게", "Dim", "变暗"),
        REMOTE_PREDICTIVE_ECHO_STYLE_NONE => ("표시 없음", "None", "无"),
        NOTIFICATIONS_DESC => ("Krill 창을 보고 있지 않을 때 에이전트 입력 대기·완료를 알리고, Dock 배지는 항상 표시합니다.", "Notify when an agent waits for input or finishes while Krill is not the active window. The Dock badge always shows.", "当 Krill 不是当前活动窗口时，在智能体等待输入或完成工作时通知。Dock 徽标会始终显示。"),
        ALERT_SOUND_DESC => ("알림을 보낼 때 소리를 함께 냅니다.", "Play a sound with notifications.", "发送通知时播放声音。"),
        KEEP_AWAKE_DESC => ("Mac이 유휴 잠자기에 들어가지 않게 합니다.", "Prevent the Mac from idle sleep.", "防止 Mac 进入空闲休眠。"),
        FILES_TITLE => ("설정 파일", "Settings files", "设置文件"),
        FILES_DESC => ("모든 항목은 파일로 직접 고칠 수 있고 저장하면 바로 반영됩니다.", "Every option can be edited in these files; saving applies immediately.", "所有选项都可以在这些文件中编辑；保存后立即生效。"),
        RECORDING_DESC => ("세션 터미널 출력을 디스크에 압축 저장합니다(이어하기·검색·복원에 사용). 끄면 새 출력이 기록되지 않습니다.", "Saves session terminal output compressed on disk (used for continue, search, and restore). When off, new output is not recorded.", "将会话终端输出压缩保存到磁盘（用于继续、搜索和恢复）。关闭后，不会记录新的输出。"),
        RECORDING_DELETE_DESC => ("디스크에 쌓인 기록만 지웁니다. 열려 있는 세션과 현재 화면은 그대로 유지됩니다.", "Deletes only the history stored on disk. Open sessions and current screens stay intact.", "仅删除磁盘上保存的历史记录。打开的会话和当前画面保持不变。"),
        SC_NEW_TAB => ("새 탭", "New tab", "新标签页"),
        SC_NEW_AGENT_TAB => ("새 에이전트 탭", "New agent tab", "新建智能体标签页"),
        SC_NEW_AGENT_N => ("{n}번 에이전트 새로 열기", "New agent {n}", "新建智能体 {n}"),
        SC_CLOSE_TAB => ("탭 닫기", "Close tab", "关闭标签页"),
        SC_REOPEN_TAB => ("닫은 탭 다시 열기", "Reopen closed tab", "重新打开已关闭的标签页"),
        SC_NEXT_TAB => ("다음 탭", "Next tab", "下一个标签页"),
        SC_PREV_TAB => ("이전 탭", "Previous tab", "上一个标签页"),
        SC_ACTIVATE_TAB => ("{n}번째 탭으로 이동", "Go to tab {n}", "转到标签页 {n}"),
        SC_SPLIT_RIGHT => ("오른쪽 분할", "Split right", "向右拆分"),
        SC_SPLIT_DOWN => ("아래 분할", "Split down", "向下拆分"),
        SC_CLOSE_PANE => ("칸 닫기", "Close pane", "关闭窗格"),
        SC_NEXT_PANE => ("다음 칸", "Next pane", "下一个窗格"),
        SC_PREV_PANE => ("이전 칸", "Previous pane", "上一个窗格"),
        SC_ZOOM_PANE => ("칸 확대 전환", "Toggle pane zoom", "切换窗格缩放"),
        SC_PANE_LEFT => ("왼쪽 칸으로", "Focus pane left", "聚焦左侧窗格"),
        SC_PANE_RIGHT => ("오른쪽 칸으로", "Focus pane right", "聚焦右侧窗格"),
        SC_PANE_UP => ("위쪽 칸으로", "Focus pane up", "聚焦上方窗格"),
        SC_PANE_DOWN => ("아래쪽 칸으로", "Focus pane down", "聚焦下方窗格"),
        SC_RESIZE_PANE_LEFT => ("칸 왼쪽으로 크기 조절", "Resize pane left", "向左调整窗格大小"),
        SC_RESIZE_PANE_RIGHT => ("칸 오른쪽으로 크기 조절", "Resize pane right", "向右调整窗格大小"),
        SC_RESIZE_PANE_UP => ("칸 위쪽으로 크기 조절", "Resize pane up", "向上调整窗格大小"),
        SC_RESIZE_PANE_DOWN => ("칸 아래쪽으로 크기 조절", "Resize pane down", "向下调整窗格大小"),
        SC_RENAME_PANE => ("칸 이름 변경", "Rename pane", "重命名窗格"),
        SC_CLEAR => ("화면 지우기", "Clear", "清除"),
        SC_SELECT_ALL => ("전체 선택", "Select all", "选择全部"),
        SC_FIND => ("찾기", "Find", "查找"),
        SC_FIND_NEXT => ("다음 찾기", "Find next", "查找下一个"),
        SC_FIND_PREV => ("이전 찾기", "Find previous", "查找上一个"),
        SC_COPY => ("복사", "Copy", "复制"),
        SC_COPY_CLEAN => ("깔끔하게 복사 (줄바꿈·기호 정리)", "Smart copy (clean wrap & borders)", "智能复制（整理换行和边框）"),
        SC_PASTE => ("붙여넣기", "Paste", "粘贴"),
        SC_SIDEBAR => ("사이드바 전환", "Toggle sidebar", "切换侧边栏"),
        SC_FOCUS_SIDEBAR => ("사이드바로 이동", "Focus sidebar", "聚焦侧边栏"),
        SC_PANEL => ("오른쪽 패널 전환", "Toggle right panel", "切换右侧面板"),
        SC_EXPLORER => ("파일 탐색기", "File explorer", "文件浏览器"),
        SC_WORKSPACE_SEARCH => ("파일 내용 검색", "Search in files", "在文件中搜索"),
        SC_TOGGLE_CHAT => ("채팅 / 터미널 보기 전환", "Toggle Chat / Terminal view", "切换对话 / 终端视图"),
        SC_JUMP => ("빠른 이동", "Jump", "快速跳转"),
        SC_COMMAND_PALETTE => ("명령 팔레트", "Command palette", "命令面板"),
        SC_PREV_SESSION => ("이전 세션", "Previous session", "上一个会话"),
        SC_NEXT_SESSION => ("다음 세션", "Next session", "下一个会话"),
        SC_NAV_BACK => ("탐색 뒤로 이동", "Navigate back", "后退"),
        SC_NAV_FORWARD => ("탐색 앞으로 이동", "Navigate forward", "前进"),
        SC_WORKTREE => ("새 워크트리", "New worktree", "新建工作树"),
        SC_FLOAT_TERMINAL => ("떠 있는 터미널", "Floating terminal", "浮动终端"),
        SC_DASHBOARD => ("에이전트 대시보드", "Agent Dashboard", "智能体仪表盘"),
        SC_NEW_WINDOW => ("새 창", "New window", "新建窗口"),
        SC_CLOSE_WINDOW => ("창 닫기", "Close window", "关闭窗口"),
        SC_QUIT => ("종료", "Quit", "退出"),
        SC_SETTINGS => ("설정", "Settings", "设置"),
        SC_ZOOM_IN => ("글자 크게 (터미널·에디터)", "Zoom in (terminal & editor)", "放大（终端与编辑器）"),
        SC_ZOOM_OUT => ("글자 작게 (터미널·에디터)", "Zoom out (terminal & editor)", "缩小（终端与编辑器）"),
        SC_ZOOM_RESET => ("기본 글자 크기 (터미널·에디터)", "Actual size (terminal & editor)", "实际大小（终端与编辑器）"),
        SC_RECORDING => ("키를 누르세요 (Esc 취소)", "Press keys (Esc to cancel)", "请按下按键（按 Esc 取消）"),
        SC_ADD_KEY => ("+ 키 추가", "+ Add key", "+ 添加按键"),
        SC_RESET => ("초기화", "Reset", "重置"),
        SC_RESET_ALL => ("전체 초기화", "Reset all", "全部重置"),
        SC_MODIFIED_BADGE => ("수정됨", "Modified", "已修改"),
        SC_GROUP_WORKTREE => ("워크트리", "Worktrees", "工作树"),
        SC_GROUP_TABS => ("탭 · 창", "Tabs & Windows", "标签页与窗口"),
        SC_GROUP_TERMINAL => ("터미널", "Terminal", "终端"),
        SC_GROUP_AGENTS => ("에이전트", "Agents", "智能体"),
        SC_GROUP_PANELS => ("오케스트레이션 · 패널", "Orchestration & Panels", "编排与面板"),
        SC_GROUP_GENERAL => ("일반", "General", "通用"),
        SC_SEARCH_PLACEHOLDER => ("명령 또는 단축키 검색…", "Search command or keys…", "搜索命令或按键…"),
        SC_SEARCH_CLEAR => ("지우기", "Clear", "清除"),
        SC_FILTER_ALL => ("전체", "All", "全部"),
        SC_FILTER_MODIFIED => ("수정됨", "Modified", "已修改"),
        SC_COUNT_SUMMARY => ("{visible}/{total}개", "{visible}/{total}", "{visible}/{total} 个"),
        SC_EMPTY => ("조건과 일치하는 단축키가 없습니다.", "No shortcuts match those filters.", "没有与这些筛选条件匹配的快捷键"),
        SC_CONFLICT => ("{key}는 이미 '{actions}'에 쓰입니다. 그래도 저장할까요?", "{key} is already used by '{actions}'. Save anyway?", "{key} 已被“{actions}”使用。仍要保存吗？"),
        SC_CONFLICT_SAVE => ("그래도 저장", "Save anyway", "仍然保存"),
        SC_CANCEL => ("취소", "Cancel", "取消"),
        SC_WRITE_FAILED => ("keys.toml 저장 실패: {error}", "Failed to save keys.toml: {error}", "无法保存 keys.toml：{error}"),
        SC_NEEDS_MODIFIER => (platform_text!("일반 키는 ⌘·⌃·⌥ 중 하나 이상과 함께 눌러야 단축키가 됩니다. 키를 지우려면 옆 ×를 누르세요.", "일반 키는 Ctrl·Alt·OS 키 중 하나 이상과 함께 눌러야 단축키가 됩니다. 키를 지우려면 옆 ×를 누르세요."), platform_text!("Plain keys need ⌘, Ctrl or ⌥ held to become a shortcut. To remove a key, press its × button.", "Plain keys need Ctrl, Alt or the OS key held to become a shortcut. To remove a key, press its × button."), platform_text!("普通按键需要同时按住 ⌘、Ctrl 或 ⌥ 才能成为快捷键。要移除按键，请按其 × 按钮。", "普通按键需要同时按住 Ctrl、Alt 或操作系统键才能成为快捷键。要移除按键，请按其 × 按钮。")),
        SC_DELETE_KEY => ("키 삭제", "Delete key", "删除按键"),
        SC_DISABLE => ("사용 안 함", "Disable", "禁用"),
        SC_DISABLED_HINT => ("사용 안 함, 초기화로 기본 키를 되돌릴 수 있습니다", "Disabled. Reset restores the default keys", "已禁用。重置会恢复默认按键"),
        SC_OFF => ("사용 안 함", "Disabled", "已禁用"),
        SC_DEFAULT_KEYS => ("기본 키 {keys}", "Default keys: {keys}", "默认按键：{keys}"),
        SC_DEFAULT_KEYS_NONE => ("없음", "none", "无"),
        SC_OPEN_KEYS => ("keys.toml 열기", "Open keys.toml", "打开 keys.toml"),
        CHECKS_TITLE => ("설정 점검", "Health checks", "健康检查"),
        CHECKS_NEVER => ("아직 검사하지 않았습니다", "Not checked yet", "尚未检查"),
        CHECKS_SUMMARY => ("{ago} 검사 · 필수 실패 {req} · 권장 주의 {rec}", "Checked {ago} · {req} required failures · {rec} recommendations", "{ago}检查 · 必需项失败 {req} 项 · 建议 {rec} 项"),
        CHECKS_JUST_NOW => ("방금", "just now", "刚刚"),
        CHECKS_MINUTES_AGO => ("{n}분 전", "{n} min ago", "{n} 分钟前"),
        CHECKS_HOURS_AGO => ("{n}시간 전", "{n} h ago", "{n} 小时前"),
        UPDATES_TITLE => ("앱 업데이트", "App updates", "应用更新"),
        UPDATES_DESC => ("새 릴리스를 확인하고 세션을 유지한 채 앱을 업데이트합니다.", "Check for new releases and update the app while keeping sessions alive.", "检查新版本，并在保持会话存活的同时更新应用。"),
        UPDATES_CHECK => ("업데이트 확인", "Check for updates", "检查更新"),
        UPDATES_CHECKING => ("확인 중…", "Checking…", "检查中…"),
        UPDATES_UP_TO_DATE => ("최신 버전입니다", "Up to date", "已是最新"),
        UPDATES_NOTES_CURRENT => ("현재 버전", "Current", "当前"),
        UPDATES_GROUP_RESTART => ("재시작하면 바뀌는 것", "What changes on restart", "重启后生效的更改"),
        UPDATES_GROUP_NEW => ("새 릴리스", "New releases", "新版本"),
        UPDATES_GROUP_NEW_HINT => ("아직 설치 준비 전입니다", "Not ready to install yet", "尚未准备好安装"),
        UPDATES_GROUP_PAST => ("지난 릴리스", "Past releases", "过去的版本"),
        UPDATES_PAST_COUNT => ("{count}개", "{count}", "{count}"),
        UPDATES_NOTE_COUNT => ("{count}개 변경", "{count} changes", "{count} 项更改"),
        UPDATES_NOTE_GITHUB => ("GitHub에서 보기", "See on GitHub", "在 GitHub 上查看"),
        UPDATES_NOTES_EMPTY => ("이 릴리스의 변경 내용은 GitHub에서 볼 수 있습니다.", "See GitHub for what changed in this release.", "请前往 GitHub 查看此版本的变更内容。"),
        UPDATES_NOTES_FAILED => ("변경 사항을 불러오지 못했습니다.", "Couldn't load release notes.", "无法加载发布说明。"),
        UPDATES_NOTES_ALL => ("GitHub에서 모든 릴리스 보기", "All releases on GitHub", "GitHub 上的所有版本"),
        UPDATES_READY => ("v{version} 준비됨", "v{version} ready", "v{version} 已就绪"),
        UPDATES_CHANNEL_MISMATCH => ("업데이트 건너뜀: 설정 채널({configured})과 받은 버전의 채널({offered})이 다릅니다", "Update skipped: settings channel ({configured}) differs from the offered build channel ({offered})", "已跳过更新：设置渠道（{configured}）与提供的构建渠道（{offered}）不一致"),
        UPDATES_RESTART => ("재시작하여 업데이트 (v{version})", "Restart to update (v{version})", "重启以更新（v{version}）"),
        UPDATES_AUTO_RESTART => ("업데이트 자동 재시작", "Auto-restart on update", "更新后自动重启"),
        UPDATES_AUTO_RESTART_DESC => ("새 버전이 준비되면 묻지 않고 앱을 재시작해 적용합니다.", "Restart the app without asking once a new version is ready.", "新版本就绪后，无需询问即可重启应用。"),
        SYMLINKS_TITLE => ("워크트리 간 공유 파일 연결 (심볼릭 링크)", "Shared files across worktrees (Symlinks)", "跨工作树共享文件（符号链接）"),
        SYMLINKS_DESC => ("새 워크트리에 원본의 파일, 폴더를 복사 없이 연결합니다. 누르는 즉시 저장됩니다.", "Links files or folders from the original into each new worktree instead of copying. Saved as soon as you click.", "将原工作树中的文件或文件夹链接到每个新工作树，而不是复制。点击后立即保存。"),
        SYMLINKS_PLACEHOLDER => ("상대 경로 (예: .env, .env.local, node_modules)", "Relative path (e.g. .env, .env.local, node_modules)", "相对路径（例如 .env、.env.local、node_modules）"),
        SYMLINKS_ADD => ("+ 심볼릭 링크 추가", "+ Add symlink", "+ 添加符号链接"),
        SYMLINKS_EMPTY => ("등록된 공유 심볼릭 링크가 없습니다.", "No shared symlinks configured.", "尚未配置共享符号链接。"),
        HOOKS_TITLE => ("저장소별 자동 실행 스크립트 (Setup·Archive 훅)", "Per-repository auto-run scripts (Setup & Archive hooks)", "按仓库配置的自动运行脚本（Setup 与 Archive 钩子）"),
        HOOKS_REPO_PLACEHOLDER => ("저장소 루트 경로 (예: /path/to/repo)", "Repository root path (e.g. /path/to/repo)", "仓库根目录路径（例如 /path/to/repo）"),
        HOOKS_SETUP_LABEL => ("만든 직후 실행할 스크립트 (Setup)", "Script to run right after creation (Setup)", "创建后立即运行的脚本（Setup）"),
        HOOKS_SETUP_PLACEHOLDER => ("예: pnpm install", "e.g. pnpm install", "例如 pnpm install"),
        HOOKS_ARCHIVE_LABEL => ("지우기 전 실행할 스크립트 (Archive)", "Script to run before removal (Archive)", "移除前运行的脚本（Archive）"),
        HOOKS_ARCHIVE_PLACEHOLDER => ("예: ./scripts/cleanup.sh", "e.g. ./scripts/cleanup.sh", "例如 ./scripts/cleanup.sh"),
        HOOKS_CLEAR => ("훅 비우기", "Clear hooks", "清除钩子"),
        HOOKS_SAVED => ("저장소 설정을 저장했습니다", "Repository configuration saved", "仓库配置已保存"),
        SYMLINK_PATH_INVALID => ("이 공유 파일 경로는 쓸 수 없습니다: {error}", "Can't use this shared file path: {error}", "无法使用此共享文件路径：{error}"),
        WORKSPACE_TRUST_PRESET => ("새 폴더 열 때 '신뢰 확인' 자동 통과", "Auto-approve workspace trust prompts", "自动批准工作区信任提示"),
        WORKSPACE_TRUST_PRESET_DESC => ("끄는 쪽이 더 안전합니다.", "Leaving it off is safer.", "关闭它更安全。"),
        WORKSPACE_TRUST_PRESET_CONFIRM_PROMPT => ("외부 에이전트 전역 설정 파일에 워크스페이스 경로 신뢰 항목을 자동으로 추가할까요?", "Allow Krill to add workspace trust entries to your local agent config files?", "允许 Krill 将工作区信任条目添加到本地智能体配置文件中吗？"),
        WORKSPACE_TRUST_PRESET_CONFIRM_DIFF => ("+ ~/.claude.json: projects[\"<path>\"].hasTrustDialogAccepted = true\n+ ~/.codex/config.toml: [projects.\"<path>\"] trust_level = \"trusted\"\n+ ~/.cursor/projects/<slug>/.workspace-trusted\n+ ~/.gemini/antigravity-cli/settings.json: trustedWorkspaces += [\"<path>\"]", "+ ~/.claude.json: projects[\"<path>\"].hasTrustDialogAccepted = true\n+ ~/.codex/config.toml: [projects.\"<path>\"] trust_level = \"trusted\"\n+ ~/.cursor/projects/<slug>/.workspace-trusted\n+ ~/.gemini/antigravity-cli/settings.json: trustedWorkspaces += [\"<path>\"]", "+ ~/.claude.json: projects[\"<path>\"].hasTrustDialogAccepted = true\n+ ~/.codex/config.toml: [projects.\"<path>\"] trust_level = \"trusted\"\n+ ~/.cursor/projects/<slug>/.workspace-trusted\n+ ~/.gemini/antigravity-cli/settings.json: trustedWorkspaces += [\"<path>\"]"),
        WORKSPACE_TRUST_PRESET_CONFIRM_YES => ("동의 후 켜기", "Agree & Enable", "同意并启用"),
        WORKSPACE_TRUST_PRESET_CANCEL => ("취소", "Cancel", "取消"),
        SPACE_TITLE => ("워크트리 디스크 용량 정리", "Worktree disk cleanup", "工作树磁盘清理"),
        SPACE_SCAN => ("용량 다시 스캔", "Rescan space", "重新扫描空间"),
        SPACE_SCANNING => ("스캔 중…", "Scanning…", "扫描..."),
        SPACE_TOTAL_SUMMARY => ("전체 {total}, 워크트리 {count}개, 빌드 아티팩트 {artifacts}", "Total {total}, {count} worktree(s), build artifacts {artifacts}", "总计 {total}，{count} 个工作树，构建产物 {artifacts}"),
        SPACE_SCANNED_AT => ("{age} 전 스캔", "Scanned {age} ago", "已扫描：{age}前"),
        SPACE_EMPTY => ("표시할 워크트리가 없습니다. 용량 다시 스캔을 눌러 확인하세요.", "No worktrees found. Press Rescan space to inspect.", "未找到工作树。请点击“重新扫描空间”进行检查。"),
        SPACE_MAIN_BADGE => ("기본", "main", "主工作树"),
        SPACE_ARTIFACTS_NONE => ("빌드 아티팩트 없음", "No build artifacts", "没有构建产物"),
        SPACE_ERROR => ("용량 스캔, 클린업 실패: {error}", "Space scan/cleanup failed: {error}", "空间扫描/清理失败：{error}"),
        CLEANUP_MODAL_DESC => ("PR 상태(Merged / Closed), 마지막 활동 경과 일수(7일 / 14일 / 30일 이상), 미커밋(dirty) 안전 필터로 정리할 워크트리를 고릅니다. 미병합 로컬 브랜치는 경고 후 보존합니다.", "Filter worktrees by PR status (Merged / Closed), idle days (7d / 14d / 30d+), and dirty safety exclusion. Unmerged local branches are preserved with a warning.", "按 PR 状态（已合并 / 已关闭）、空闲天数（7 天 / 14 天 / 30 天以上）和未提交安全排除条件筛选工作树。未合并的本地分支会保留并显示警告。"),
        CLEANUP_FILTER_PR => ("PR 상태", "PR status", "PR 状态"),
        CLEANUP_PR_BOTH => ("병합됨 + 닫힘", "Merged + Closed", "已合并 + 已关闭"),
        CLEANUP_PR_MERGED => ("병합됨", "Merged", "已合并"),
        CLEANUP_PR_CLOSED => ("닫힘", "Closed", "已关闭"),
        CLEANUP_PR_ANY => ("전체", "All", "全部"),
        CLEANUP_FILTER_IDLE => ("경과 일수", "Idle age", "空闲天数"),
        CLEANUP_IDLE_ALL => ("전체", "Any", "任意"),
        CLEANUP_IDLE_7D => ("7일 이상", "7d+", "7 天以上"),
        CLEANUP_IDLE_14D => ("14일 이상", "14d+", "14 天以上"),
        CLEANUP_IDLE_30D => ("30일 이상", "30d+", "30 天以上"),
        CLEANUP_FILTER_SAFETY => ("안전 필터", "Safety filter", "安全筛选"),
        CLEANUP_EXCLUDE_DIRTY => ("미커밋(dirty) 워크트리 제외", "Exclude dirty worktrees", "排除有未提交更改的工作树"),
        CLEANUP_EMPTY => ("현재 필터 조건과 일치하는 정리 대상 워크트리가 없습니다.", "No worktrees match the current cleanup filters.", "没有符合当前清理筛选条件的工作树。"),
        CLEANUP_SELECT_ALL => ("전체 선택", "Select all", "选择全部"),
        CLEANUP_DESELECT_ALL => ("선택 해제", "Clear selection", "清除选择"),
        CLEANUP_EXECUTE => ("선택 워크트리 일괄 삭제 ({count})", "Delete selected worktrees ({count})", "删除所选工作树（{count}）"),
        CLEANUP_EXECUTING => ("정리 중…", "Cleaning up…", "正在整理…"),
        CLEANUP_BADGE_CLEAN => ("클린", "Clean", "干净"),
        CLEANUP_BADGE_DIRTY => ("미커밋 {n}", "Dirty {n}", "未提交 {n}"),
        CLEANUP_BADGE_IDLE => ("{days}일 경과", "{days}d idle", "空闲 {days} 天"),
        CLEANUP_RESULT_SUMMARY => ("결과: 워크트리 {removed}개 삭제 ({size} 확보), 실패 {failed}개, 브랜치 {deleted}개 정리, 미병합 브랜치 {preserved}개 보존", "Result: {removed} removed ({size} freed), {failed} failed, {deleted} branch(es) deleted, {preserved} unmerged branch(es) preserved", "结果：已移除 {removed} 个（释放 {size}），失败 {failed} 个，已删除 {deleted} 个分支，已保留 {preserved} 个未合并分支"),
        CLEANUP_COND_SUMMARY => ("조건: {pr}, {idle}, {safety}", "Filters: {pr}, {idle}, {safety}", "筛选条件：{pr}、{idle}、{safety}"),
        CLEANUP_COND_DIRTY_EXCLUDED => ("미커밋 제외", "dirty excluded", "已排除未提交更改"),
        CLEANUP_COND_DIRTY_INCLUDED => ("미커밋 포함", "dirty included", "已包含未提交更改"),
        CLEANUP_SAFETY_OFF_WARNING => ("안전 필터가 꺼져 있습니다. 미커밋 변경과 미추적 파일, 무시된 파일이 워크트리와 함께 지워지고 되돌릴 수 없습니다. 유효한 공유 심링크는 연결만 풀고 원본은 남깁니다.", "The safety filter is off. Uncommitted changes, untracked files, and ignored files are deleted with the worktree and can't be recovered. Valid shared symlinks are only unlinked, and their originals stay.", "安全筛选已关闭。未提交的更改、未跟踪文件和被忽略的文件会随工作树一起删除，且无法恢复。有效的共享符号链接只会解除链接，原始文件会保留。"),
        CLEANUP_SAFETY_OFF_SHORT => ("안전 필터 꺼짐, 미커밋 변경도 함께 지워집니다", "Safety filter off, uncommitted changes are deleted too", "安全筛选已关闭，未提交的更改也会被删除"),
        CLEANUP_PREVIEW_TITLE => ("선택 {count}개, {size} 확보 예정", "{count} selected, {size} to free", "已选择 {count} 个，将释放 {size}"),
        CLEANUP_PREVIEW_DESC => ("브랜치 {deleted}개 삭제, 미병합 브랜치 {preserved}개 보존 예정{dirty}. 되돌릴 수 없습니다.", "{deleted} branch(es) to delete, {preserved} unmerged branch(es) to keep{dirty}. This can't be undone.", "将删除 {deleted} 个分支，保留 {preserved} 个未合并分支{dirty}。此操作无法撤销。"),
        CLEANUP_PREVIEW_DIRTY => (", 미커밋 포함 {n}개", ", {n} with uncommitted changes", "，其中 {n} 个有未提交更改"),
        CLEANUP_PREVIEW_IDLE => ("고르면 지워질 내용을 여기에 먼저 보여 줍니다.", "What would be deleted appears here once you select worktrees.", "选择工作树后，这里会显示将被删除的内容。"),
        CLEANUP_BADGE_PR => ("PR {state}", "PR {state}", "PR {state}"),
        CLEANUP_BADGE_NO_PR => ("PR 없음", "No PR", "无 PR"),
        CLEANUP_RULES_TOGGLE => ("보호 규칙 {rules}개, 지금 보호 중 {protected}개", "{rules} protection rules, {protected} protected now", "{rules} 条保护规则，当前受保护 {protected} 个"),
        CLEANUP_RULE_MAIN => ("기본 워크트리는 정리 대상에 들어가지 않습니다.", "The main worktree is never a cleanup target.", "主工作树绝不会成为清理目标。"),
        CLEANUP_RULE_LOCKED => ("잠긴 워크트리는 잠금을 풀기 전까지 지우지 않습니다.", "Locked worktrees stay until they are unlocked.", "已锁定的工作树会一直保留，直到解锁。"),
        CLEANUP_RULE_SESSION => ("세션의 작업 폴더가 안에 있는 워크트리는 건너뜁니다. 세션을 닫은 뒤 다시 실행합니다.", "Worktrees containing a session's working folder are skipped. Close the session and run cleanup again.", "包含会话工作文件夹的工作树会被跳过。请关闭该会话后再次运行清理。"),
        CLEANUP_RULE_SESSION_UNKNOWN => ("실행 중인 세션을 확인하지 못하면 아무것도 지우지 않습니다.", "If running sessions can't be checked, nothing is deleted.", "如果无法检查正在运行的会话，则不会删除任何内容。"),
        CLEANUP_RULE_DIRTY => ("안전 필터가 켜져 있으면 미커밋 변경, 미추적 파일, 무시된 파일이 있는 워크트리를 제외하고, 삭제 직전에 한 번 더 확인합니다. 유효한 공유 심링크는 예외입니다.", "With the safety filter on, worktrees with uncommitted changes, untracked files, or ignored files are excluded and checked again right before deletion. Valid shared symlinks are the exception.", "启用安全筛选后，存在未提交更改、未跟踪文件或被忽略文件的工作树会被排除，并在删除前再次检查。有效的共享符号链接除外。"),
        CLEANUP_RULE_BRANCH => ("브랜치는 기본 워크트리 HEAD에 병합된 것만 지웁니다. 미병합 브랜치는 남깁니다.", "Only branches merged into the main worktree's HEAD are deleted. Unmerged branches stay.", "仅删除已合并到主工作树 HEAD 的分支。未合并的分支会保留。"),
        CLEANUP_RULE_NESTED => ("안에 다른 워크트리가 등록되어 있으면 지우지 않습니다. 안쪽을 먼저 지웁니다.", "A worktree containing another registered worktree isn't deleted. Remove the inner one first.", "包含另一个已注册工作树的工作树不会被删除。请先移除内部的工作树。"),
        CLEANUP_REASON_MAIN => ("기본 워크트리는 지우지 않습니다.", "The main worktree is never removed.", "主工作树绝不会被移除。"),
        CLEANUP_REASON_LOCKED => ("잠겨 있어 지우지 않습니다. 잠금을 먼저 풀어야 합니다.", "Locked, so it isn't removed. Unlock it first.", "已锁定，因此不会移除。请先解锁。"),
        CLEANUP_REASON_FILTER => ("지금 조건 밖입니다.", "Outside the current filters.", "不在当前筛选条件内。"),
        CLEANUP_REASON_SESSION => ("실행 중인 세션이 있어 건너뜁니다. 세션을 닫으면 지울 수 있습니다.", "Skipped because a session is running here. Close the session to remove it.", "由于此处有会话正在运行而被跳过。请关闭会话后再移除。"),
        CLEANUP_REASON_DIRTY => ("미커밋 {n}개, 안전 필터로 제외합니다.", "{n} uncommitted, excluded by the safety filter.", "{n} 项未提交更改，已被安全筛选排除。"),
        CLEANUP_DIRTY_HINT => ("미커밋 수에는 미추적 파일과 무시된 파일도 들어갑니다. target, node_modules가 실제 폴더로 있으면 여기에 걸립니다. 유효한 공유 심링크는 예외입니다.", "The uncommitted count includes untracked and ignored files, so a real target or node_modules folder counts. Valid shared symlinks are the exception.", "未提交计数包含未跟踪文件和被忽略的文件，因此实际存在的 target 或 node_modules 文件夹也会计入。有效的共享符号链接除外。"),
        DISK_HISTORY_BANNER => ("터미널 녹화 기록이 {size}를 차지하고 있습니다. 기록을 비우면 디스크 여유 공간을 즉시 확보할 수 있습니다.", "Terminal session recordings are using {size}. Clear history to reclaim disk space immediately.", "终端会话录制占用 {size}。清除历史记录可立即回收磁盘空间。"),
        DISK_HISTORY_CLEAR_BTN => ("녹화 기록 비우기", "Clear recordings", "清除录制"),
        DISK_HISTORY_CLEARING => ("비우는 중…", "Clearing…", "正在清除…"),
        CLEANUP_POLICY_SECTION => ("워크스페이스 정리 정책", "Workspace cleanup policy", "工作区清理策略"),
        CLEANUP_POLICY_KEEP_WHEN => ("로컬 파일 보호 기준", "Protect local files", "保护本地文件"),
        CLEANUP_POLICY_KEEP_WHEN_DESC => ("정책 기반 정리 시 미커밋 변경만 보호할지 무시된 로컬 파일까지 보호할지 정합니다.", "Choose whether policy-based cleanup protects uncommitted changes only or also ignored local files.", "选择基于策略的清理是仅保护未提交更改，还是同时保护被忽略的本地文件。"),
        CLEANUP_POLICY_KEEP_UNCOMMITTED => ("미커밋 변경만", "Uncommitted", "未提交"),
        CLEANUP_POLICY_KEEP_ANY_LOCAL => ("모든 로컬 파일", "Any local files", "所有本地文件"),
        CLEANUP_POLICY_MERGED => ("병합된 워크트리 정리", "Clean up merged worktrees", "清理已合并的工作树"),
        CLEANUP_POLICY_MERGED_DESC => ("기본 브랜치에 병합되었거나 PR이 머지된 워크트리를 정리 대상으로 봅니다.", "Mark worktrees merged into main or with a merged PR for cleanup.", "将已合并到主分支或 PR 已合并的工作树标记为可清理。"),
        CLEANUP_POLICY_UNCHANGED => ("변경 없는 워크트리 정리", "Clean up unchanged worktrees", "清理未更改的工作树"),
        CLEANUP_POLICY_UNCHANGED_DESC => ("기준 브랜치와 동일한 상태로 지정 기간이 지난 워크트리를 정리합니다.", "Remove worktrees with no changes from base after the chosen idle period.", "在经过所选空闲期后，移除与基线相比没有更改的工作树。"),
        CLEANUP_POLICY_INACTIVE => ("비활성 워크트리 정리", "Clean up inactive worktrees", "清理不活跃的工作树"),
        CLEANUP_POLICY_INACTIVE_DESC => ("지정 기간 동안 활동이 없는 워크트리를 보관하거나 삭제합니다.", "Archive or delete worktrees that stay inactive for the chosen period.", "对在所选时长内保持不活跃的工作树进行归档或删除。"),
        CLEANUP_POLICY_ACTION_ARCHIVE => ("보관", "Archive", "归档"),
        CLEANUP_POLICY_ACTION_DELETE => ("삭제", "Delete", "删除"),
        CLEANUP_POLICY_DAYS_1 => ("1일", "1d", "1天"),
        CLEANUP_POLICY_DAYS_3 => ("3일", "3d", "3天"),
        CLEANUP_POLICY_DAYS_7 => ("7일", "7d", "7 天"),
        CLEANUP_POLICY_DAYS_14 => ("14일", "14d", "14 天"),
        CLEANUP_POLICY_DAYS_30 => ("30일", "30d", "30 天"),
        CLEANUP_POLICY_DAYS_90 => ("90일", "90d", "90 天"),
        CLEANUP_POLICY_WORKERS => ("해제된 워커 워크트리 정리", "Clean up released worker worktrees", "清理已释放的工作者工作树"),
        CLEANUP_POLICY_WORKERS_DESC => ("오케스트레이션에서 해제된 자식 워크트리를 정리 대상으로 포함합니다.", "Include released orchestration child worktrees in cleanup.", "将编排中已释放的子工作树纳入清理。"),
        AUTOMATIONS_SUCCEEDED => ("성공", "Succeeded", "成功"),
        AUTOMATIONS_FAILED => ("실패", "Failed", "失败"),
        AUTOMATIONS_SKIPPED => ("건너뜀", "Skipped", "已跳过"),
        AUTOMATIONS_ACTIVE => ("실행 중", "Active", "当前"),
        AUTOMATIONS_NAME => ("이름", "Name", "名称"),
        AUTOMATIONS_SCHEDULE => ("예약 · UTC", "Schedule · UTC", "计划 · UTC"),
        AUTOMATIONS_AGENT => ("에이전트", "Agent", "智能体"),
        AUTOMATIONS_SESSION => ("세션", "Session", "会话"),
        AUTOMATIONS_FRESH => ("매번 새 세션", "Fresh each run", "每次运行新建"),
        AUTOMATIONS_REUSE_SESSION => ("실행 중인 세션 재사용", "Reuse live session", "复用活动会话"),
        AUTOMATIONS_GRACE => ("누락된 실행 유예 · 분", "Missed-run grace · minutes", "错过运行后的宽限时间 · 分钟"),
        AUTOMATIONS_OFF => ("끄기", "Off", "关闭"),
        AUTOMATIONS_NONE => ("없음", "None", "无"),
        AUTOMATIONS_EXTRA_ARGS => ("추가 인자", "Extra arguments", "额外参数"),
        AUTOMATIONS_PRECHECK_TIMEOUT => ("사전 검사 제한 시간 · 초", "Precheck timeout · seconds", "预检查超时 · 秒"),
        AUTOMATIONS_BASE_BRANCH => ("기준 브랜치", "Base branch", "基础分支"),
        AUTOMATIONS_TEMPLATE_AUDIT => ("평일 저장소 감사", "Weekday repo audit", "工作日仓库审计"),
        AUTOMATIONS_TEMPLATE_RELEASE => ("주간 릴리스 준비 점검", "Release readiness", "发布准备情况"),
        AUTOMATIONS_TEMPLATE_DAILY => ("일일 변경 사항 리뷰", "Daily change review", "每日变更回顾"),
        AUTOMATIONS_TEMPLATE_HOURLY => ("매시간 작업 큐 점검", "Hourly queue check", "每小时排队检查"),
        AUTOMATIONS_AUDIT_PROMPT => ("최근 커밋, 실패한 테스트와 코드 품질 위험을 점검하고 후속 작업을 정리하세요.", "Audit recent commits, failing tests and code quality risks. Summarize follow-up tasks.", "审查最近的提交、失败的测试和代码质量风险。总结后续任务。"),
        AUTOMATIONS_RELEASE_PROMPT => ("릴리스 차단 요인, 커밋하지 않았거나 병합하지 않은 작업을 확인하고 변경 내역을 요약하세요.", "Check release blockers, uncommitted and unmerged work. Summarize the changelog.", "检查发布阻碍、未提交和未合并的工作。总结变更日志。"),
        AUTOMATIONS_DAILY_PROMPT => ("최근 변경 사항과 미해결 후속 작업을 리뷰하고 다음 작업을 제안하세요.", "Review recent changes and open follow-ups. Suggest next steps.", "检查最近的更改并创建后续事项。建议下一步操作。"),
        AUTOMATIONS_HOURLY_PROMPT => ("작업 트리 변경 사항과 대기 중인 작업을 확인하고 우선순위를 정리하세요.", "Check working tree changes and pending tasks. Summarize priorities.", "检查工作区更改和待处理任务。总结优先级。"),
        AUTOMATIONS_HOURLY => ("매시간", "Hourly", "每小时"),
        AUTOMATIONS_DAILY => ("매일", "Daily", "每天"),
        AUTOMATIONS_WEEKDAYS => ("평일", "Weekdays", "工作日"),
        AUTOMATIONS_WEEKLY => ("매주", "Weekly", "每周"),
        AUTOMATIONS_CUSTOM => ("직접 입력", "Custom", "自定义"),
        AUTOMATIONS_INVALID_NUMBER => ("숫자 입력 범위를 확인하세요.", "Check the numeric field ranges.", "请检查数值字段的范围。"),
        AUTOMATIONS_EDIT_TITLE => ("자동화 편집: {id}", "Edit Automation: {id}", "编辑自动化：{id}"),
        AUTOMATIONS_NEW_TITLE => ("새 자동화", "New Automation", "新建自动化"),
        SCHEDULES_TITLE => ("예약 자동 실행 (스케줄)", "Scheduled auto-run", "计划自动运行"),
        SCHEDULES_DESC => ("정해진 시각에 또는 버튼 한 번으로 에이전트 작업을 자동 실행합니다. 실행 전 조건 검사(Precheck: 조건이 맞을 때만 실행)와 다른 작업과 섞이지 않는 별도 작업 공간(격리 워크트리)을 쓸 수 있습니다.", "Runs agent tasks on a schedule or with one click. Optionally checks a condition first (Precheck: run only when it passes) and uses a separate workspace (isolated worktree) so tasks never mix.", "按计划或一键运行智能体任务。可选先检查条件（预检查：仅通过时运行），并使用单独的工作区（隔离工作树），避免任务互相混杂。"),
        SCHEDULE_ADD_BTN => ("+ 스케줄 추가", "+ Add Schedule", "+ 添加计划"),
        SCHEDULE_OPEN_TOML => ("schedules.toml 열기", "Open schedules.toml", "打开 schedules.toml"),
        SCHEDULE_EMPTY => ("등록된 스케줄이 없습니다. '+ 스케줄 추가'를 눌러 자동화 작업을 등록하세요.", "No schedules configured. Click '+ Add Schedule' to create an automated task.", "尚未配置计划。点击“+ 添加计划”创建自动化任务。"),
        SCHEDULE_FIELD_ID => ("스케줄 ID", "Schedule ID", "计划 ID"),
        SCHEDULE_FIELD_ID_PLACEHOLDER => ("예: nightly-audit", "e.g. nightly-audit", "例如 nightly-audit"),
        SCHEDULE_FIELD_CRON => ("실행 시각 (Cron · UTC 5필드)", "Run time (Cron · 5-field UTC)", "运行时间（Cron · 5 字段 UTC）"),
        SCHEDULE_FIELD_CRON_HINT => ("분 시 일 월 요일 순서입니다. 예: 0 9 * * 1-5 = 평일 오전 9시(UTC).", "Order: minute hour day month weekday. E.g. 0 9 * * 1-5 = 9am UTC on weekdays.", "顺序：分钟 小时 日 月 星期。例如 0 9 * * 1-5 表示工作日 UTC 上午 9 点。"),
        SCHEDULE_FIELD_CRON_PLACEHOLDER => ("예: 0 9 * * 1-5", "e.g. 0 9 * * 1-5", "例如 0 9 * * 1-5"),
        SCHEDULE_FIELD_CWD => ("작업 폴더 (cwd)", "Working Directory (cwd)", "工作目录（cwd）"),
        SCHEDULE_FIELD_CWD_PLACEHOLDER => (
            if cfg!(windows) {
                "예: C:\\Users\\me\\project"
            } else if cfg!(target_os = "macos") {
                "예: /Users/me/project"
            } else {
                "예: /home/me/project"
            },
            if cfg!(windows) {
                "e.g. C:\\Users\\me\\project"
            } else if cfg!(target_os = "macos") {
                "e.g. /Users/me/project"
            } else {
                "e.g. /home/me/project"
            },
            if cfg!(windows) {
                "例如 C:\\Users\\me\\project"
            } else if cfg!(target_os = "macos") {
                "例如 /Users/me/project"
            } else {
                "例如 /home/me/project"
            },
        ),
        SCHEDULE_FIELD_COMMAND => ("실행 명령 (비우면 claude)", "Command (blank for claude)", "命令（留空则使用 claude）"),
        SCHEDULE_FIELD_COMMAND_PLACEHOLDER => ("예: claude 또는 sh -c '...'", "e.g. claude or sh -c '...'", "例如 claude 或 sh -c '...'"),
        SCHEDULE_FIELD_PROMPT => ("전달 프롬프트 (선택)", "Prompt (optional)", "提示词（可选）"),
        SCHEDULE_FIELD_PROMPT_PLACEHOLDER => ("세션 시작 후 전달할 프롬프트", "Prompt sent after session starts", "会话启动后发送的提示词"),
        SCHEDULE_FIELD_PRECHECK => ("실행 전 조건 검사 (Precheck · 선택)", "Condition check before running (Precheck · optional)", "运行前的条件检查（预检查 · 可选）"),
        SCHEDULE_FIELD_PRECHECK_HINT => ("이 명령이 성공(exit 0)할 때만 에이전트를 깨웁니다. 예: 바뀐 파일이 있을 때만 실행. 비우면 항상 실행합니다.", "Wakes the agent only when this command succeeds (exit 0). E.g. run only when files changed. Blank means always run.", "仅当此命令成功（退出码 0）时才唤醒智能体。例如仅在文件发生更改时运行。留空表示始终运行。"),
        SCHEDULE_FIELD_PRECHECK_PLACEHOLDER => ("예: git status --porcelain | grep -q .", "e.g. git status --porcelain | grep -q .", "例如 git status --porcelain | grep -q ."),
        SCHEDULE_FIELD_WORKSPACE_MODE => ("작업 공간 방식", "Workspace style", "工作区方式"),
        SCHEDULE_MODE_REUSE => ("기존 폴더에 이어쓰기", "Continue in current folder", "在当前文件夹中继续"),
        SCHEDULE_MODE_ISOLATE => ("복사본에서 따로 실행", "Run on a separate copy", "在单独副本中运行"),
        SCHEDULE_RUN_NOW => ("즉시 실행", "Run Now", "立即运行"),
        SCHEDULE_EDIT => ("편집", "Edit", "编辑"),
        SCHEDULE_REMOVE => ("삭제", "Remove", "移除"),
        SCHEDULE_SAVE => ("저장", "Save", "保存"),
        SCHEDULE_CANCEL => ("취소", "Cancel", "取消"),
        SCHEDULE_RUNS_TITLE => ("최근 실행 기록 (Runs)", "Recent Runs", "最近的运行"),
        SCHEDULE_RUNS_EMPTY => ("아직 실행 기록이 없습니다.", "No schedule runs recorded yet.", "还没有记录到计划运行。"),
        SCHEDULE_STATUS_SKIPPED => ("생략됨 (skipped)", "Skipped", "已跳过"),
        SCHEDULE_STATUS_SPAWNED => ("실행 중 (spawned)", "Running", "运行中"),
        SCHEDULE_STATUS_FINISHED => ("완료 (finished)", "Finished", "已完成"),
        SCHEDULE_STATUS_FAILED => ("실패 (failed)", "Failed", "失败"),
        SCHEDULE_VIEW_LOG => ("로그 보기", "View Log", "查看日志"),
        SCHEDULE_CLOSE_LOG => ("로그 닫기", "Close Log", "关闭日志"),
        SCHEDULE_LOG_TITLE => ("실행 로그: {id} · {datetime}", "Run Log: {id} · {datetime}", "运行日志：{id} · {datetime}"),
        SCHEDULE_RUN_TIME => ("{date} {time} ({timezone})", "{date} {time} ({timezone})", "{date} {time}（{timezone}）"),
        SCHEDULE_RUN_EXIT => ("종료 {code}", "exit {code}", "退出码 {code}"),
        SCHEDULE_PRECHECK_PREFIX => ("사전 검사", "precheck", "预检查"),
        SCHEDULE_RUN_SESSION => ("세션 #{id}", "session #{id}", "会话 #{id}"),
        SCHEDULE_LOG_EMPTY => ("(캡처된 터미널 출력이 없습니다)", "(No terminal output captured)", "（未捕获到终端输出）"),
        SCHEDULE_ERR_ID => ("스케줄 ID는 1~64자의 영문, 숫자, _, -만 사용할 수 있습니다.", "Schedule ID must be 1..=64 ASCII letters, digits, _ or -.", "计划 ID 必须为 1–64 个 ASCII 字母、数字、_ 或 -。"),
        SCHEDULE_ERR_CWD => ("작업 폴더(cwd)는 비어 있지 않은 절대 경로여야 합니다.", "Working directory (cwd) must be a non-empty absolute path.", "工作目录（cwd）必须是非空的绝对路径。"),
        SCHEDULE_ERR_CRON => ("올바른 UTC 5필드 Cron 표현식을 입력해 주세요 (예: 0 9 * * 1-5).", "Invalid 5-field UTC cron expression (e.g. 0 9 * * 1-5).", "无效的 5 字段 UTC Cron 表达式（例如 0 9 * * 1-5）。"),
        SCHEDULE_ERR_COMMAND_EMPTY => ("실행 명령을 입력해 주세요.", "Schedule command must not be empty.", "计划命令不能为空。"),
        SCHEDULE_ERR_COMMAND_INVALID => ("유효하지 않은 실행 명령 형식입니다.", "Invalid schedule command.", "无效的计划命令。"),
        SCHEDULE_ERR_COMMAND_ESCAPE => ("실행 명령의 이스케이프(\\)가 끝나지 않았습니다.", "Unterminated escape in schedule command.", "计划命令中的转义序列未结束。"),
        SCHEDULE_ERR_COMMAND_QUOTE => ("실행 명령의 따옴표가 닫히지 않았습니다.", "Unclosed quote in schedule command.", "计划命令中的引号未闭合。"),
        SCHEDULE_ERR_PROMPT => ("전달 프롬프트는 널 문자 없이 32 KiB 이하여야 합니다.", "Schedule prompt must not contain NUL bytes and must be at most 32 KiB.", "计划提示词不得包含 NUL 字节，且最多为 32 KiB。"),
        SCHEDULE_ERR_PRECHECK => ("Precheck 명령은 널 문자 없이 8 KiB 이하여야 합니다.", "Precheck command must not contain NUL bytes and must be at most 8 KiB.", "预检查命令不得包含 NUL 字节，且最多为 8 KiB。"),
        SCHEDULE_ACTIVE => ("활성", "Active", "当前"),
        SCHEDULE_PAUSED => ("일시정지", "Paused", "已暂停"),
        PROJECT_SECTION_THIS => ("이 프로젝트", "This project", "此项目"),
        PROJECT_SECTION_SCHEDULES => ("예약 작업 {n}", "Schedules {n}", "计划任务 {n}"),
        PROJECT_CHANGED_COUNT => ("바뀐 항목 {n}개", "{n} unsaved changes", "{n} 项未保存的更改"),
        PROJECT_MENU_SHARED => ("공유 {n}", "Shared {n}", "共享 {n}"),
        WORKFLOW_REPO_TITLE => ("적용할 프로젝트", "Project", "项目"),
        WORKTREE_LOCATION_TITLE => ("워크트리 생성 위치", "Worktree location", "工作树位置"),
        WORKTREE_LOCATION_PLACEHOLDER => ("기본: ~/Krill/worktrees/<프로젝트명>", "Default: ~/Krill/worktrees/<project>", "默认：~/Krill/worktrees/<project>"),
        WORKTREE_LOCATION_DEFAULT => ("기본값 사용", "Use default", "使用默认值"),
        WORKTREE_LOCATION_DESC => ("비워 두면 기본 위치를 씁니다. 상대 경로는 프로젝트 원본 폴더 기준이고, 기존 워크트리는 이동하지 않습니다.", "Leave empty for the default. Relative paths start at the main project folder, and existing worktrees stay in place.", "留空则使用默认位置。相对路径从主项目文件夹开始，现有工作树会保留在原处。"),
        QC_DESC => ("자주 쓰는 명령어, 프롬프트를 활성 터미널에 붙여넣습니다. 실행은 직접 Enter로 합니다.", "Pastes saved commands and prompts into the active terminal. Press Enter yourself to run them.", "将已保存的命令和提示词粘贴到当前终端。请自行按 Enter 运行。"),
        QC_NAME_PLACEHOLDER => ("라벨", "Label", "标签"),
        QC_TEXT_PLACEHOLDER => ("명령어 또는 프롬프트", "Command or prompt", "命令或提示词"),
        QC_ADD => ("+ 추가", "+ Add", "+ 添加"),
        QC_SAVE => ("저장", "Save", "保存"),
        QC_EDIT => ("편집", "Edit", "编辑"),
        QC_CANCEL => ("취소", "Cancel", "取消"),
        QC_EMPTY => ("등록된 빠른 명령이 없습니다. 위 칸에서 자주 쓰는 명령어나 프롬프트를 추가하세요.", "No quick commands configured. Add a frequently used command or prompt above.", "尚未配置快捷命令。请在上方添加常用命令或提示词。"),
        INSTALL_SUMMARY_COUNT => ("설치된 도구 {installed} / {total}개", "{installed} / {total} tools installed", "已安装 {installed} / {total} 个工具"),
        INSTALL_SUMMARY_DESC => ("백그라운드에서 설치하고 결과를 이 자리에서 보여 줍니다. 관리자 권한(sudo)이나 대화형 입력이 필요하면 행을 펼쳐 터미널에서 설치를 누르세요.", "Installs run in the background and results appear here. If sudo or interactive input is needed, expand the row and use Install in terminal.", "安装会在后台运行，结果显示在此处。如果需要 sudo 或交互式输入，请展开该行并使用“在终端中安装”。"),
        INSTALL_RESCAN => ("상태 새로고침", "Refresh status", "刷新状态"),
        INSTALL_SCANNING => ("확인 중…", "Checking…", "检查中…"),
        INSTALL_ALL_FRONTIER => ("미설치 AI CLI 일괄 설치", "Install missing AI CLIs", "安装缺少的 AI CLI"),
        INSTALL_CAT_FRONTIER => ("프론티어 AI 코딩 CLI", "Frontier AI Coding CLIs", "前沿 AI 编程 CLI"),
        INSTALL_CAT_FRONTIER_DESC => ("Claude Code, Codex CLI, Antigravity CLI를 원클릭으로 설치합니다.", "Install Claude Code, Codex CLI, and Antigravity CLI in one click.", "一键安装 Claude Code、Codex CLI 和 Antigravity CLI。"),
        INSTALL_CAT_CORE => ("필수 개발 도구 (Git, Node.js, GitHub CLI)", "Core Developer Tools (Git, Node.js, GitHub CLI)", "核心开发工具（Git、Node.js、GitHub CLI）"),
        INSTALL_CAT_CORE_DESC => ("버전 관리, PR 생성, 패키지 기반 CLI 실행에 필요한 기본 도구입니다.", "Essential tools for version control, pull requests, and running Node-based CLIs.", "用于版本控制、拉取请求和运行基于 Node 的 CLI 的必备工具。"),
        INSTALL_CAT_RUNTIME => ("패키지 매니저, 모던 런타임", "Package Managers & Modern Runtimes", "包管理器与现代运行时"),
        INSTALL_CAT_RUNTIME_DESC => ("새 PC 세팅 시 함께 설치하면 편리한 패키지 매니저와 초고속 Python, JS 런타임입니다.", "Handy package managers and fast Python/JS runtimes for setting up a new machine.", "用于设置新电脑的便捷包管理器和高速 Python/JS 运行时。"),
        INSTALL_DESC_CLAUDE => ("Anthropic 공식 터미널 코딩 에이전트", "Anthropic's official terminal coding agent", "Anthropic 官方终端编程智能体"),
        INSTALL_DESC_CODEX => ("OpenAI 공식 터미널 코딩 에이전트", "OpenAI's official terminal coding agent", "OpenAI 官方终端编程智能体"),
        INSTALL_DESC_AGY => ("Google Antigravity 에이전트 CLI", "Google Antigravity agent CLI", "Google Antigravity 智能体 CLI"),
        INSTALL_DESC_GIT => ("분산 버전 관리 및 워크트리 필수 도구", "Distributed version control and worktree tool", "分布式版本控制与工作树工具"),
        INSTALL_DESC_NODE => ("JavaScript 런타임 및 npm 패키지 실행 환경", "JavaScript runtime and npm package environment", "JavaScript 运行时和 npm 包环境"),
        INSTALL_DESC_GH => ("터미널에서 GitHub PR, 이슈, 인증을 다루는 공식 CLI", "Official GitHub CLI for PRs, issues, and auth", "用于 PR、议题和身份验证的官方 GitHub CLI"),
        INSTALL_DESC_BREW => ("macOS 표준 패키지 매니저", "The missing package manager for macOS", "macOS 上缺失的包管理器"),
        INSTALL_DESC_WINGET => ("Windows 공식 패키지 매니저", "Official Windows Package Manager", "Windows 官方包管理器"),
        INSTALL_DESC_UV => ("Rust 기반 초고속 Python 패키지, 버전 매니저", "Extremely fast Python package and project manager", "极快的 Python 包和项目管理器"),
        INSTALL_DESC_BUN => ("올인원 고속 JavaScript/TypeScript 런타임, 패키지 매니저", "All-in-one fast JavaScript/TypeScript runtime & package manager", "一体化高速 JavaScript/TypeScript 运行时与包管理器"),
        INSTALL_DESC_PNPM => ("디스크 공간을 아끼는 고속 Node 패키지 매니저", "Fast, disk space efficient Node package manager", "快速、节省磁盘空间的 Node 包管理器"),
        INSTALL_STATUS_INSTALLED => ("설치됨", "Installed", "已安装"),
        INSTALL_STATUS_INSTALLING => ("설치 중…", "Installing…", "正在安装…"),
        INSTALL_STATUS_FAILED => ("설치 안 됨, 오류", "Not installed, error", "未安装，出错"),
        INSTALL_STATUS_QUEUED => ("설치 대기 중…", "Queued…", "已排队…"),
        INSTALL_VERIFY_FAILED => ("명령은 끝났지만 실행 파일, 버전을 확인하지 못했습니다. 출력 로그와 설치 경로를 확인한 뒤 다시 스캔하세요.", "The command finished, but the executable and version could not be verified. Check the output and install path, then rescan.", "命令已结束，但无法验证可执行文件和版本。请检查输出和安装路径，然后重新扫描。"),
        INSTALL_BREW_TERMINAL => ("Homebrew 첫 설치에는 관리자 인증이 필요할 수 있습니다. ‘터미널에서 설치’로 진행한 뒤 다시 스캔하세요.", "Homebrew setup may require administrator authentication. Use Install in terminal, then rescan.", "Homebrew 安装可能需要管理员身份验证。请使用“在终端中安装”，然后重新扫描。"),
        INSTALL_WINGET_MANUAL => ("WinGet은 Windows의 앱 설치 관리자에서 설치·업데이트합니다. ‘터미널에서 설치’로 공식 설치 안내를 여세요.", "Install or update WinGet through Windows App Installer. Use Install in terminal to open the official setup page.", "通过 Windows 应用安装程序安装或更新 WinGet。使用“在终端中安装”打开官方设置页面。"),
        INSTALL_MISSING_PREREQUISITE => ("{tool}이 필요합니다. 이 화면에서 먼저 설치한 뒤 다시 실행하세요.", "{tool} is required. Install it on this page first, then retry.", "需要 {tool}。请先在此页面安装，然后重试。"),
        INSTALL_BTN_INSTALL => ("원클릭 설치", "One-click install", "一键安装"),
        INSTALL_BTN_INSTALLING => ("설치 중…", "Installing…", "正在安装…"),
        INSTALL_BTN_REINSTALL => ("업데이트", "Update", "更新"),
        INSTALL_BTN_UP_TO_DATE => ("최신 버전", "Up to date", "已是最新"),
        INSTALL_STATUS_UPDATE_AVAILABLE => ("{current} (최신 {latest})", "{current} ({latest} available)", "{current}（可用 {latest}）"),
        INSTALL_COPY_CMD => ("설치 명령어 복사", "Copy install command", "复制安装命令"),
        INSTALL_LOG_DONE => ("출력 로그", "Output log", "输出日志"),
        INSTALL_LOG_FAILED => ("오류 로그 보기", "View error log", "查看错误日志"),
        INSTALL_ALIAS_TITLE => ("AI 프로바이더 CLI 에일리어스 (단축 명령어)", "AI Provider CLI Aliases", "AI 提供商 CLI 别名"),
        INSTALL_ALIAS_DESC => ("짧은 별칭(예: cc, cx, ag)으로 에이전트를 바로 실행할 수 있도록 셸 설정 파일(.zshrc / .bashrc / PowerShell 프로필)과 Krill 빠른 명령에 등록합니다.", "Register short aliases (e.g. cc, cx, ag) in your shell profile (.zshrc, .bashrc, or PowerShell profile) and Krill quick commands.", "在 shell 配置文件（.zshrc、.bashrc 或 PowerShell 配置文件）和 Krill 快捷命令中注册短别名（例如 cc、cx、ag）。"),
        INSTALL_ALIAS_YOLO_WARNING => ("YOLO 별칭 {n}개는 권한 확인 없이 실행합니다.", "{n} YOLO alias(es) run without permission prompts.", "{n} 个 YOLO 别名会在没有权限提示的情况下运行。"),
        INSTALL_ALIAS_MODE_YOLO => ("YOLO (자동 승인 포함)", "YOLO (auto-approve)", "YOLO（自动批准）"),
        INSTALL_ALIAS_MODE_NORMAL => ("기본 실행", "Standard", "标准"),
        INSTALL_ALIAS_DISABLED => ("비워 두면 등록 안 함", "Leave blank to skip", "留空则跳过"),
        INSTALL_ALIAS_SYNC_QC => ("Krill 빠른 명령(Quick Commands)에도 함께 등록", "Also sync to Krill Quick Commands", "同时同步到 Krill 快捷命令"),
        INSTALL_ALIAS_SAVE_BTN => ("에일리어스 적용", "Apply aliases", "应用别名"),
        INSTALL_ALIAS_REMOVE_BTN => ("블록 제거", "Remove aliases", "移除别名"),
        INSTALL_ALIAS_SAVED => ("에일리어스를 저장했습니다: {path} (새 터미널부터 적용됩니다)", "Saved aliases to {path} (applies to new terminals)", "已将别名保存到 {path}（适用于新终端）"),
        INSTALL_ALIAS_REMOVED => ("셸 설정에서 Krill 에일리어스 블록을 제거했습니다.", "Removed Krill alias block from shell profile.", "已从 shell 配置文件中移除 Krill 别名块。"),
        INSTALL_ALIAS_ERR_INVALID => ("'{alias}'은(는) 유효한 별칭 이름이 아닙니다 (영문, 숫자, _, - 만 가능).", "'{alias}' is not a valid alias name (ASCII letters, digits, _, - only).", "“{alias}”不是有效的别名（只能使用 ASCII 字母、数字、_、-）。"),
        TRANSLATE_THINKING_TITLE => ("생각 과정 자동 번역", "Auto-translate thinking", "自动翻译思考过程"),
        TRANSLATE_THINKING_DESC => ("한국어 또는 중국어(간체) 설정 시 영어로 출력되는 에이전트 생각 과정을 실시간으로 해당 언어로 번역합니다.", "Automatically translate English agent thinking into Korean or Simplified Chinese when that UI language is active.", "当界面语言为韩语或简体中文时，自动将英文智能体思考过程实时翻译为该语言。"),
    }
    chat {
        PROMPT_PLACEHOLDER => ("무엇이든 물어보세요", "Ask anything", "随心输入"),
        BOT_EMPTY_TITLE => ("{name}님과 채팅을 시작하세요", "Start a chat with {name}", "与 {name} 开始对话"),
        BOT_EMPTY_SUBTITLE => ("{name}에게 무엇이든 물어보세요. 채팅이 바뀌어도 중요한 것은 기억합니다.", "Ask {name} anything. It remembers what matters across chats.", "有任何问题都可以问 {name}。它会在不同对话之间记住重要内容。"),
        MEMORY_UPDATED => ("메모리 업데이트됨", "Memory updated", "记忆已更新"),
        MEMORY_ADDED_COUNT => ("{n}개 추가", "{n} added", "新增 {n} 项"),
        MEMORY_REMOVED_COUNT => ("{n}개 제거", "{n} removed", "移除 {n} 项"),
        MEMORY_CHANGE_COUNT => ("{n}개 변경", "{n} changes", "{n} 项变更"),
        MEMORY_ROW_ADDED => ("추가됨", "Added", "已添加"),
        MEMORY_ROW_REMOVED => ("제거됨", "Removed", "已移除"),
        MEMORY_INDEX_CHANGED => ("MEMORY.md 변경됨", "MEMORY.md changed", "MEMORY.md 已更改"),
        MEMORY_OPEN => ("메모리 열기", "Open memory", "打开记忆"),
        WORKED_FOR => ("{time} 작업 완료", "Worked for {time}", "耗时 {time}"),
        WORKING_FOR => ("{time} 작업 중", "Working for {time}", "已工作 {time}"),
        AGENT_RESPONDING => ("에이전트가 응답하는 중", "Agent is responding", "智能体正在回复"),
        TOGGLE_TURN_DETAILS => ("턴 세부정보 전환", "Toggle turn details", "切换回合详情"),
        FORK_FROM_RESPONSE => ("이 응답에서 분기", "Fork from this response", "从此回复创建分支"),
        FORK_FROM_RESPONSE_TIP => ("이 응답에서 분기합니다. 새 채팅에는 이 턴의 끝까지 전체 응답이 포함됩니다.", "Fork from this response. The new chat includes this whole response, up to the end of its turn.", "从此回复创建分支。新聊天将包含本轮结束前的完整回复。"),
        REWIND_TO_HERE => ("여기로 되돌리기", "Rewind to here", "回溯到此处"),
        REWIND_TO_HERE_TIP => ("이 지점까지 대화를 되돌립니다. 원본 기록은 안전하게 백업됩니다.", "Rewind conversation to this point. The original transcript is safely backed up.", "将对话回溯到此处。原始记录已安全备份。"),
        FORK_FAILED => ("대화를 분기하지 못했습니다", "Could not fork conversation", "无法创建对话分支"),
        REWIND_FAILED => ("대화를 되돌리지 못했습니다", "Could not rewind conversation", "无法回溯对话"),
        REWIND_DONE => ("{n}개 턴까지 되돌렸습니다", "Rewound to {n} turn(s)", "已回溯到 {n} 轮"),
        SCROLL_MESSAGE_TO_TOP => ("이 메시지를 맨 위로 스크롤", "Scroll this message to top", "将此消息滚动到顶部"),
        MESSAGE_TIME_YESTERDAY => ("어제 {time}", "Yesterday {time}", "昨天 {time}"),
        MESSAGE_CLOCK_AM => ("오전 {h}:{m}", "{h}:{m} AM", "上午 {h}:{m}"),
        MESSAGE_CLOCK_PM => ("오후 {h}:{m}", "{h}:{m} PM", "下午 {h}:{m}"),
        MESSAGE_MONTHS => ("1월,2월,3월,4월,5월,6월,7월,8월,9월,10월,11월,12월", "Jan,Feb,Mar,Apr,May,Jun,Jul,Aug,Sep,Oct,Nov,Dec", "1月,2月,3月,4月,5月,6月,7月,8月,9月,10月,11月,12月"),
        MESSAGE_WEEKDAYS => ("일요일,월요일,화요일,수요일,목요일,금요일,토요일", "Sunday,Monday,Tuesday,Wednesday,Thursday,Friday,Saturday", "星期日,星期一,星期二,星期三,星期四,星期五,星期六"),
        MESSAGE_DATE => ("{month} {day}일 {time}", "{month} {day}, {time}", "{month}{day}日 {time}"),
        MESSAGE_DATE_YEAR => ("{year}년 {month} {day}일 {time}", "{month} {day}, {year}, {time}", "{year}年{month}{day}日 {time}"),
        MESSAGE_FULL => ("{year}년 {month} {day}일 {weekday} {time}", "{weekday}, {month} {day}, {year} at {time}", "{year}年{month}{day}日 {weekday} {time}"),
        PAUSED_BANNER => ("일시정지됨. 다시 켜기 전까지 아무것도 실행하지 않습니다.", "Paused. Nothing runs for you until you turn it back on.", "已暂停。在你重新开启之前，不会为你运行任何内容。"),
        PAUSED_RESUME => ("다시 시작", "Resume", "恢复"),
        HOME_BANNER_LABEL => ("{name} 페이지 열기", "Open {name}'s page", "打开{name}的页面"),
        OFFER_HEADING => ("새 봇", "New bot", "新机器人"),
        OFFER_CREATE => ("봇 만들기", "Create bot", "创建机器人"),
        OFFER_NOT_NOW => ("나중에", "Not now", "暂不"),
        OFFER_CREATED => ("만들었습니다", "Created", "创建时间"),
        OFFER_DISMISSED => ("나중에로 미룸", "Not now", "暂不"),
        OFFER_OPEN => ("열기", "Open", "打开"),
        SCHEDULED_RUN => ("예약됨", "Scheduled", "按计划"),
        RUN_INSTRUCTIONS => ("지침", "Instructions", "指令"),
        COPY_INSTRUCTIONS => ("지침 복사", "Copy instructions", "复制指令"),
        SERVER_DOWN_TITLE => ("{host}에 연결할 수 없음", "Can’t reach {host}", "无法连接到 {host}"),
        SERVER_RECONNECTING_TITLE => ("{host}에 다시 연결하는 중", "Reconnecting to {host}", "正在重新连接到 {host}"),
        SERVER_DOWN_BODY => ("{host}에서 Krill이 실행 중인지 확인한 뒤 다시 연결하세요.", "Check that Krill is running on {host}, then reconnect.", "请检查 Krill 是否正在 {host} 上运行，然后重新连接。"),
        SERVER_RECONNECTING_BODY => ("서버 연결이 끊겼습니다. Krill이 자동으로 다시 시도하고 있습니다.", "The connection to the server dropped. Krill is retrying automatically.", "与服务器的连接已断开。Krill 正在自动重试。"),
        SERVER_RECONNECT => ("다시 연결", "Reconnect", "重新连接"),
        SERVER_DOWN_SECS => ("연결 끊김 {n}초", "Down for {n} sec", "已断开 {n} 秒"),
        SERVER_DOWN_MINS => ("연결 끊김 {n}분", "Down for {n} min", "已断开 {n} 分钟"),
        PERMISSION_FULL_ACCESS => ("전체 접근", "Full access", "完全访问"),
        PERMISSION_ASK => ("승인 요청", "Ask for approval", "请求批准"),
        PERMISSION_FULL_ACCESS_DESC => ("편집이나 명령 전에 묻지 않습니다", "Never asks before edits or commands", "编辑或运行命令前从不询问"),
        PERMISSION_ASK_DESC => ("설정에서 허용하지 않은 편집과 명령 전에 묻습니다", "Asks before edits and commands your settings don't allow", "在设置未允许的编辑和命令前询问"),
        WORKSPACE_FOLDER => ("폴더", "Folder", "文件夹"),
        NOTE_ADDED => ("{item} 추가", "Added {item}", "已添加 {item}"),
        NOTE_COMMENTED => ("{item} 댓글", "Commented on {item}", "已对 {item} 发表评论"),
        NOTE_LINKED => ("{item}에 {link} 연결", "Linked {link} to {item}", "已将 {link} 关联到 {item}"),
        NOTE_STARTED => ("{item} 시작", "Started {item}", "已开始 {item}"),
        NOTE_MARKED => ("{item} 완료로 표시", "Marked {item} done", "已将 {item} 标记为完成"),
        NOTE_CANCELED => ("{item} 취소", "Canceled {item}", "已取消 {item}"),
        NOTE_ASKED => ("{item} 확인 요청", "Asked you about {item}", "已向你询问 {item} 的情况"),
        NOTE_MOVED => ("{item} 상태를 {status}으로 변경", "Moved {item} to {status}", "已将 {item} 移至 {status}"),
        NOTE_UPDATED => ("{item} 수정", "Updated {item}", "已更新 {item}"),
        NOTE_YOU_ADDED => ("내가 {item} 추가", "You added {item}", "你添加了 {item}"),
        NOTE_YOU_COMMENTED => ("내가 {item} 댓글 작성", "You commented on {item}", "你评论了 {item}"),
        NOTE_YOU_MARKED => ("내가 {item} 완료로 표시", "You marked {item} done", "你将 {item} 标记为完成"),
        NOTE_YOU_CANCELED => ("내가 {item} 취소", "You canceled {item}", "你取消了 {item}"),
        NOTE_YOU_MOVED => ("내가 {item} 상태를 {status}으로 변경", "You moved {item} to {status}", "你将 {item} 移至 {status}"),
        NOTE_YOU_CHANGED => ("내가 {item} 수정", "You changed {item}", "你修改了 {item}"),
        NOTE_OPEN_ITEM => ("항목 열기: {title}", "Open item: {title}", "打开条目：{title}"),
        NOTICE_UPDATE => ("{name}의 업데이트", "Update from {name}", "来自 {name} 的更新"),
        NOTICE_MESSAGE => ("{name}의 메시지", "Message from {name}", "来自 {name} 的消息"),
        REVIEW_DONE => ("터미널에서 확인했어요 · 입력 다시 허용", "Checked in Term · enable sending", "已在终端确认 · 启用发送"),
        PROMPT_REVIEW => ("본문을 붙여넣은 뒤 전송을 마치지 못했습니다. 초안을 보존했습니다. 중복 전송 전에 터미널에서 확인하세요.", "The text was pasted but submission did not finish. Your draft is preserved. Check in Term before sending again.", "文本已粘贴，但提交未完成。你的草稿已保留。请先在终端中检查，再重新发送。"),
        MULTILINE_BLOCKED => ("이 터미널은 여러 줄 붙여넣기를 지원하지 않습니다. 초안을 보존했습니다. 터미널에서 확인하세요.", "This terminal does not support multiline paste. Your draft is preserved. Check in Term.", "此终端不支持多行粘贴。你的草稿已保留。请在终端中检查。"),
        YOU => ("나", "You", "你"),
        ASSISTANT => ("에이전트", "Assistant", "助手"),
        REASONING => ("생각 과정", "Thinking", "思考"),
        TOOL_CALL => ("도구 실행", "Tool call", "工具调用"),
        TOOL_RESULT => ("도구 결과", "Tool result", "工具结果"),
        QUESTION => ("질문", "Question", "疑问"),
        PERMISSION => ("승인 요청", "Approval required", "需要批准"),
        DETAILS => ("상세", "Details", "详情"),
        SHOW_DETAILS => ("상세 펼치기", "Show details", "显示详情"),
        HIDE_DETAILS => ("상세 접기", "Hide details", "隐藏详情"),
        CODE => ("코드", "Code", "代码"),
        JUMP_LATEST => ("최신 메시지로", "Jump to latest", "跳到最新消息"),
        EMPTY_TITLE => ("에이전트와 작업을 시작하세요", "Start working with your agent", "开始使用你的智能体"),
        PROMPT_FAILED => ("입력을 전달하지 못했습니다. 초안을 보존했습니다. 다시 전송하세요.", "Could not deliver input. Your draft is preserved. Retry sending.", "无法发送输入。你的草稿已保留。请重试发送。"),
        ACCOUNT_SWITCHING_BLOCKED => ("계정 전환이 진행 중입니다. 완료되거나 취소한 뒤 보낼 수 있습니다.", "Account switch in progress. Wait for it to finish or cancel it before sending.", "账户切换正在进行中。请等待完成或先取消，再发送。"),
        ACCOUNT_SWITCH_FAILED_BLOCKED => ("계정 전환이 실패해 입력이 일시 중지되었습니다. 전환을 취소하면 원래 계정으로 계속할 수 있습니다.", "Account switch failed and input is paused. Cancel the switch to continue on the original account.", "账户切换失败，输入已暂停。取消切换以继续使用原账户。"),
        REQUEST_READY => ("현재 터미널 요청과 일치합니다", "Matches the current terminal request", "与当前终端请求匹配"),
        REQUEST_UNVERIFIED => ("현재 요청을 확인할 수 없습니다. 터미널에서 확인하세요.", "Cannot verify the current request. Check in Term.", "无法验证当前请求。请在终端中检查。"),
        REQUEST_SENDING => ("입력을 전달하는 중…", "Delivering input…", "正在发送输入…"),
        REQUEST_QUEUED => ("입력 큐에 전달했습니다. 응답 확인 대기 중…", "Input queued. Waiting for response confirmation…", "输入已排队。正在等待响应确认…"),
        REQUEST_CONFIRMED => ("응답 결과를 확인했습니다", "Response result confirmed", "响应结果已确认"),
        REQUEST_FAILED => ("입력을 전달하지 못했습니다. 선택을 유지했습니다. 다시 시도하세요.", "Could not deliver input. Your selection is preserved. Retry.", "无法发送输入。你的选择已保留。请重试。"),
        REQUEST_REVIEW => ("응답을 확인하지 못했습니다. 중복 입력을 피하려면 터미널에서 확인하세요.", "Response unconfirmed. Check in Term before sending more input.", "响应未确认。请先在终端中检查，再发送更多输入。"),
        SEND => ("전송", "Send", "发送"),
        STOP => ("정지", "Stop", "停止"),
        STOPPING => ("정지 중…", "Stopping…", "正在停止…"),
        SEND_AFTER_STOP => ("정지 후 실행할 메시지 보내기", "Send a message to run after the stop", "发送消息，在停止后运行"),
        TOOL_ERROR => ("실행 오류", "Error", "错误"),
        POLL_FAILED => ("대화 기록을 불러오지 못했습니다. 자동으로 다시 시도합니다. 터미널에서 세션을 확인할 수 있습니다.", "Could not load conversation history. Retrying automatically. You can view the session in Term.", "无法加载对话历史。正在自动重试。你可以在终端中查看会话。"),
        EMPTY_BOUND => ("새 메시지를 입력하세요", "Enter a new message", "输入一条新消息"),
        EMPTY_UNBOUND => ("새 메시지를 입력하세요. 오른쪽 위 터미널 버튼으로 언제든 원시 터미널을 볼 수 있습니다.", "Enter a new message. Switch to Term in the top-right to view the raw terminal at any time.", "输入一条新消息。随时可切换到右上角的终端，查看原始终端内容。"),
        SUBMIT => ("제출 ({n})", "Submit ({n})", "提交（{n}）"),
        APPROVE => ("승인 (y)", "Approve (y)", "批准（y）"),
        DENY => ("거부 (n)", "Deny (n)", "拒绝（n）"),
        REFRESH => ("새로고침", "Refresh", "刷新"),
        TERM => ("터미널 →", "Term →", "终端 →"),
        AGENT_FALLBACK => ("에이전트", "Agent", "智能体"),
        MODEL_DEFAULT => ("기본값", "Default", "默认"),
        ELAPSED_SEC => ("{s}초", "{s}s", "{s}秒"),
        ELAPSED_MIN => ("{m}분", "{m}m", "{m}分"),
        ELAPSED_MIN_SEC => ("{m}분 {s}초", "{m}m {s}s", "{m}分 {s}秒"),
        ELAPSED_HOUR => ("{h}시간", "{h}h", "{h}小时"),
        ELAPSED_HOUR_MIN => ("{h}시간 {m}분", "{h}h {m}m", "{h}小时 {m}分"),
        COPY => ("복사", "Copy", "复制"),
        COPIED => ("복사됨", "Copied", "已复制"),
        COPY_CODE => ("코드 복사", "Copy code", "复制代码"),
        STEP_READ => ("읽기", "Read", "读"),
        STEP_EDIT => ("수정", "Edit", "编辑"),
        STEP_SEARCH => ("검색", "Search", "搜索"),
        STEP_COMMAND => ("명령", "Command", "命令"),
        STEP_OTHER => ("도구", "Tool", "工具"),
        STATE_WORKING => ("작업 중", "Working", "工作中"),
        STATE_WAITING => ("응답 대기", "Waiting", "等待中"),
        STATE_BLOCKED => ("승인 대기", "Blocked", "受阻"),
        PICKER_MODEL => ("모델", "Model", "模型"),
        PICKER_EFFORT => ("사고 수준", "Thinking level", "思考级别"),
        PICKER_WAIT => ("에이전트가 입력을 기다릴 때 바꿀 수 있습니다", "Available while the agent waits for input", "智能体等待输入时可切换"),
        PICKER_MODEL_SEARCH_PLACEHOLDER => ("모델 검색…", "Search models…", "搜索模型…"),
        PICKER_MODEL_NO_MATCH => ("일치하는 모델이 없습니다", "No matching models", "没有匹配的模型"),
        PICKER_LOADING => ("모델 목록을 불러오는 중입니다", "Loading models…", "正在加载模型…"),
        PICKER_UNAVAILABLE => ("이 세션에서는 실시간 모델 변경을 지원하지 않습니다", "Live model switching isn't available in this session", "此会话不支持实时切换模型"),
        PICKER_CLI_NOT_FOUND => ("Antigravity CLI를 찾을 수 없습니다", "Antigravity CLI was not found", "未找到 Antigravity CLI"),
        PICKER_CLI_TOO_OLD => ("모델 변경에는 최신 버전의 CLI가 필요합니다", "Update the CLI to switch models here", "请更新 CLI 以在此处切换模型"),
        PICKER_LIST_FAILED => ("모델 목록을 불러오지 못했습니다. 잠시 후 다시 시도하세요", "Could not load models. Try again in a moment", "无法加载模型。请稍后重试"),
        PICKER_WINDOWS_UNAVAILABLE => ("Windows에서는 실시간 모델 변경을 지원하지 않습니다", "Live model switching isn't available on Windows", "Windows 不支持实时切换模型"),
        PICKER_CONFIRM_IN_TERM => ("터미널에서 확인이 필요합니다. Term 보기에서 진행하세요", "Confirmation needed in terminal. Confirm in Term", "需要在终端中确认。请在终端中完成"),
        PICKER_NOT_CONFIRMED => ("변경 확인 응답을 받지 못했습니다. 터미널을 확인해 주세요", "Model change wasn't confirmed. Check the terminal", "模型更改未获确认。请检查终端"),
        PICKER_SESSION_UNAVAILABLE => ("세션이 응답하지 않아 변경하지 못했습니다", "Could not reach the session to apply changes", "无法连接会话以应用更改"),
        EFFORT_AUTO => ("자동", "Auto", "自动"),
        EFFORT_DEFAULT => ("기본", "Default", "默认"),
        EFFORT_MINIMAL => ("최소", "Minimal", "最低"),
        EFFORT_LOW => ("낮음", "Low", "低"),
        EFFORT_MEDIUM => ("보통", "Medium", "中"),
        EFFORT_HIGH => ("높음", "High", "高"),
        EFFORT_XHIGH => ("매우 높음", "Extra high", "极高"),
        EFFORT_MAX => ("최대", "Max", "最大"),
        EFFORT_ULTRA => ("울트라", "Ultra", "极致"),
        EFFORT_NONE => ("없음", "None", "无"),
        EFFORT_OFF => ("끄기", "Off", "关闭"),
        CONTEXT_USED => ("컨텍스트 {percent}% 사용", "{percent}% of context used", "上下文已用 {percent}%"),
        CONTEXT_BREAKDOWN_TIP => ("컨텍스트 {percent}% ({used}/{window})\n입력: {input} · 캐시 읽기: {cache_read} · 캐시 생성: {cache_write} · 출력: {output}", "Context {percent}% ({used}/{window})\nInput: {input} · Cache read: {cache_read} · Cache write: {cache_write} · Output: {output}", "上下文 {percent}%（{used}/{window}）\n输入：{input} · 缓存读取：{cache_read} · 缓存写入：{cache_write} · 输出：{output}"),
        PROMPT_CACHE_REMAINING => ("프롬프트 캐시 남은 시간 {time}", "Prompt cache expires in {time}", "提示词缓存将在 {time} 后过期"),
        RUN_READ => ("파일 {n}개 확인", "Read {n} file(s)", "读取了 {n} 个文件"),
        RUN_EDIT => ("파일 {n}개 수정", "Changed {n} file(s)", "更改了 {n} 个文件"),
        RUN_SEARCH => ("{n}번 검색", "Searched {n} time(s)", "搜索了 {n} 次"),
        RUN_COMMAND => ("명령 {n}번 실행", "Ran {n} command(s)", "运行了 {n} 条命令"),
        RUN_OTHER => ("기타 작업 {n}건", "Did {n} other step(s)", "执行了 {n} 个其他步骤"),
        RUN_REASONING => ("생각 {n}회", "Thought {n} time(s)", "思考了 {n} 次"),
        RUN_ACTIVITY => ("작업 내역", "Tool activity", "工具活动"),
        RUN_ERROR => ("일부 작업 실패", "Tool error", "工具错误"),
        RUN_SHOW => ("작업 내역 펼치기", "Show tool activity", "显示工具活动"),
        RUN_HIDE => ("작업 내역 접기", "Hide tool activity", "隐藏工具活动"),
        STEP_INPUT => ("실행 입력", "Tool input", "工具输入"),
        STEP_OUTPUT => ("실행 결과", "Tool output", "工具输出"),
        STEP_NOTE => ("메모", "Note", "备注"),
        SHOW_FULL_MESSAGE => ("전체 보기", "Show full message", "显示完整消息"),
        SHOW_LESS => ("접기", "Show less", "收起"),
        WRAP_LINES => ("줄 바꿈 켜기", "Wrap lines", "自动换行"),
        DISABLE_LINE_WRAP => ("줄 바꿈 끄기", "Disable line wrap", "关闭自动换行"),
        COPY_MESSAGE => ("메시지 복사", "Copy message", "复制消息"),
        QUOTE_MESSAGE => ("인용", "Quote", "引用"),
        REUSE_PROMPT => ("다시 입력", "Reuse", "复用"),
        MINIMAP_TURN => ("턴 {n}", "Turn {n}", "第 {n} 轮"),
        DIFF_MORE_LINES => ("… +{n}줄 더", "… +{n} more line(s)", "…另有 +{n} 行"),
        RUN_FAILED_N => ("{n}개 실패", "{n} failed", "{n} 个失败"),
        RUN_READ_ONE => ("파일 {n}개 읽음", "Read {n} file", "读取了 {n} 个文件"),
        RUN_READ_MANY => ("파일 {n}개 읽음", "Read {n} files", "读取了 {n} 个文件"),
        RUN_READ_LIVE_ONE => ("파일 {n}개 읽는 중", "Reading {n} file", "正在读取 {n} 个文件"),
        RUN_READ_LIVE_MANY => ("파일 {n}개 읽는 중", "Reading {n} files", "正在读取 {n} 个文件"),
        RUN_EDIT_ONE => ("파일 {n}개 수정", "Edited {n} file", "编辑了 {n} 个文件"),
        RUN_EDIT_MANY => ("파일 {n}개 수정", "Edited {n} files", "编辑了 {n} 个文件"),
        RUN_EDIT_LIVE_ONE => ("파일 {n}개 수정 중", "Editing {n} file", "正在编辑 {n} 个文件"),
        RUN_EDIT_LIVE_MANY => ("파일 {n}개 수정 중", "Editing {n} files", "正在编辑 {n} 个文件"),
        RUN_SEARCH_ONE => ("{n}번 검색", "Searched {n} time", "搜索了 {n} 次"),
        RUN_SEARCH_MANY => ("{n}번 검색", "Searched {n} times", "搜索了 {n} 次"),
        RUN_SEARCH_LIVE => ("검색 중", "Searching", "正在搜索"),
        RUN_SEARCH_LIVE_MANY => ("{n}번 검색 중", "Searching {n} times", "正在执行 {n} 次搜索"),
        RUN_LIST_ONE => ("폴더 {n}개 확인", "Listed {n} directory", "列出了 {n} 个目录"),
        RUN_LIST_MANY => ("폴더 {n}개 확인", "Listed {n} directories", "列出了 {n} 个目录"),
        RUN_LIST_LIVE_ONE => ("폴더 {n}개 확인 중", "Listing {n} directory", "正在列出 {n} 个目录"),
        RUN_LIST_LIVE_MANY => ("폴더 {n}개 확인 중", "Listing {n} directories", "正在列出 {n} 个目录"),
        RUN_COMMAND_ONE => ("명령 {n}번 실행", "Ran {n} command", "运行了 {n} 条命令"),
        RUN_COMMAND_MANY => ("명령 {n}번 실행", "Ran {n} commands", "运行了 {n} 条命令"),
        RUN_COMMAND_LIVE_ONE => ("명령 {n}번 실행 중", "Running {n} command", "正在运行 {n} 条命令"),
        RUN_COMMAND_LIVE_MANY => ("명령 {n}번 실행 중", "Running {n} commands", "正在运行 {n} 条命令"),
        RUN_FETCH_ONE => ("페이지 {n}개 확인", "Fetched {n} page", "获取了 {n} 个页面"),
        RUN_FETCH_MANY => ("페이지 {n}개 확인", "Fetched {n} pages", "获取了 {n} 个页面"),
        RUN_FETCH_LIVE_ONE => ("페이지 {n}개 읽는 중", "Fetching {n} page", "正在获取 {n} 个页面"),
        RUN_FETCH_LIVE_MANY => ("페이지 {n}개 읽는 중", "Fetching {n} pages", "正在获取 {n} 个页面"),
        RUN_WEB_ONE => ("웹 {n}번 검색", "Searched web {n} time", "搜索网页 {n} 次"),
        RUN_WEB_MANY => ("웹 {n}번 검색", "Searched web {n} times", "搜索网页 {n} 次"),
        RUN_WEB_LIVE => ("웹 검색 중", "Searching the web", "正在搜索网页"),
        RUN_AGENT_ONE => ("서브에이전트 {n}개 실행", "Ran {n} subagent", "运行了 {n} 个子智能体"),
        RUN_AGENT_MANY => ("서브에이전트 {n}개 실행", "Ran {n} subagents", "运行了 {n} 个子智能体"),
        RUN_AGENT_LIVE_ONE => ("서브에이전트 {n}개 실행 중", "Running {n} subagent", "正在运行 {n} 个子智能体"),
        RUN_AGENT_LIVE_MANY => ("서브에이전트 {n}개 실행 중", "Running {n} subagents", "正在运行 {n} 个子智能体"),
        RUN_TODO_ONE => ("할 일 {n}개 정리", "Updated {n} task", "更新了 {n} 个任务"),
        RUN_TODO_MANY => ("할 일 {n}개 정리", "Updated {n} tasks", "更新了 {n} 个任务"),
        RUN_TODO_LIVE_ONE => ("할 일 {n}개 정리 중", "Updating {n} task", "正在更新 {n} 个任务"),
        RUN_TODO_LIVE_MANY => ("할 일 {n}개 정리 중", "Updating {n} tasks", "正在更新 {n} 个任务"),
        RUN_MCP_ONE => ("외부 도구 {n}번 호출", "Called {n} external tool", "调用了 {n} 个外部工具"),
        RUN_MCP_MANY => ("외부 도구 {n}번 호출", "Called {n} external tools", "调用了 {n} 个外部工具"),
        RUN_MCP_LIVE_ONE => ("외부 도구 {n}번 호출 중", "Calling {n} external tool", "正在调用 {n} 个外部工具"),
        RUN_MCP_LIVE_MANY => ("외부 도구 {n}번 호출 중", "Calling {n} external tools", "正在调用 {n} 个外部工具"),
        RUN_TOOL_ONE => ("도구 {n}개 실행", "Ran {n} tool", "运行了 {n} 个工具"),
        RUN_TOOL_MANY => ("도구 {n}개 실행", "Ran {n} tools", "运行了 {n} 个工具"),
        RUN_TOOL_LIVE_ONE => ("도구 {n}개 실행 중", "Running {n} tool", "正在运行 {n} 个工具"),
        RUN_TOOL_LIVE_MANY => ("도구 {n}개 실행 중", "Running {n} tools", "正在运行 {n} 个工具"),
        VERB_READ_DONE => ("읽음", "Read", "读"),
        VERB_READ_LIVE => ("읽는 중", "Reading", "正在读取"),
        VERB_READ_FAIL => ("읽기 실패", "Tried to read", "尝试读取"),
        VERB_EDIT_DONE => ("수정", "Edited", "编辑了"),
        VERB_EDIT_LIVE => ("수정 중", "Editing", "正在编辑"),
        VERB_EDIT_FAIL => ("수정 실패", "Tried to edit", "尝试编辑"),
        VERB_RUN_DONE => ("실행", "Ran", "运行了"),
        VERB_RUN_LIVE => ("실행 중", "Running", "运行中"),
        VERB_RUN_FAIL => ("실행 실패", "Tried to run", "尝试运行"),
        VERB_SEARCH_DONE => ("검색", "Searched", "搜索了"),
        VERB_SEARCH_LIVE => ("검색 중", "Searching", "正在搜索"),
        VERB_SEARCH_FAIL => ("검색 실패", "Tried to search", "尝试搜索"),
        VERB_LIST_DONE => ("목록", "Listed", "列出了"),
        VERB_LIST_LIVE => ("목록 확인 중", "Listing", "正在列出"),
        VERB_LIST_FAIL => ("목록 실패", "Tried to list", "尝试列出"),
        VERB_FETCH_DONE => ("가져옴", "Fetched", "获取了"),
        VERB_FETCH_LIVE => ("가져오는 중", "Fetching", "正在获取"),
        VERB_FETCH_FAIL => ("가져오기 실패", "Tried to fetch", "尝试获取"),
        VERB_WEB_DONE => ("웹 검색", "Searched the web", "搜索了网页"),
        VERB_WEB_LIVE => ("웹 검색 중", "Searching the web", "正在搜索网页"),
        VERB_WEB_FAIL => ("웹 검색 실패", "Tried to search the web", "尝试搜索网页"),
        VERB_AGENT_DONE => ("서브에이전트", "Subagent", "子智能体"),
        VERB_AGENT_LIVE => ("서브에이전트 실행 중", "Running subagent", "正在运行子智能体"),
        VERB_AGENT_FAIL => ("서브에이전트 실패", "Subagent failed", "子智能体失败"),
        VERB_TODO_DONE => ("할 일", "Updated tasks", "已更新任务"),
        VERB_TODO_LIVE => ("할 일 정리 중", "Updating tasks", "正在更新任务"),
        VERB_TODO_FAIL => ("할 일 실패", "Tried to update tasks", "尝试更新任务"),
        VERB_MCP_DONE => ("호출", "Called", "已调用"),
        VERB_MCP_LIVE => ("호출 중", "Calling", "正在调用"),
        VERB_MCP_FAIL => ("호출 실패", "Tried to call", "尝试调用"),
        VERB_OTHER_DONE => ("실행", "Ran", "运行了"),
        VERB_OTHER_LIVE => ("실행 중", "Running", "运行中"),
        VERB_OTHER_FAIL => ("실행 실패", "Tried to run", "尝试运行"),
        ATTACH_FILE => ("파일 첨부…", "Attach file…", "附加文件…"),
        ATTACH_IMAGE_BADGE => ("이미지", "Image", "图片"),
        ATTACH_REMOVE => ("첨부파일 삭제", "Remove attachment", "移除附件"),
        QUEUED_ATTACHMENT_ONE => ("+첨부 {n}개", "+{n} attachment", "+{n} 个附件"),
        QUEUED_ATTACHMENT_MANY => ("+첨부 {n}개", "+{n} attachments", "+{n} 个附件"),
        DISMISS_ERROR => ("닫기", "Dismiss", "关闭"),
        ATTACH_REMOTE_UPLOAD_FAILED => ("원격 호스트로 첨부 파일을 올리지 못했습니다.", "Could not upload attachment to the remote host.", "无法将附件上传到远程主机。"),
        IMAGE_NUMBER => ("이미지 #{number}", "Image #{number}", "图片 #{number}"),
        IMAGE_VIEW => ("이미지 보기", "View image", "查看图片"),
        IMAGE_PREVIEW_UNAVAILABLE => ("미리보기를 사용할 수 없습니다.", "Preview unavailable", "预览不可用"),
        IMAGE_PREVIOUS => ("이전 이미지", "Previous image", "上一张图片"),
        IMAGE_NEXT => ("다음 이미지", "Next image", "下一张图片"),
        IMAGE_CLOSE => ("닫기", "Close", "关闭"),
        IMAGE_REMOVED => ("이미지가 제거됨", "Image removed", "图片已移除"),
        IMAGE_ZOOM_OUT => ("축소", "Zoom out", "缩小"),
        IMAGE_ZOOM_IN => ("확대", "Zoom in", "放大"),
        IMAGE_FIT => ("화면에 맞추기", "Fit to screen", "适应屏幕"),
        IMAGE_COPY_PNG => ("PNG로 복사", "Copy as PNG", "复制为 PNG"),
        IMAGE_COPIED_PNG => ("PNG로 복사했습니다", "Copied as PNG", "已复制为 PNG"),
        PENDING_SENDING => ("전송 중…", "Sending…", "正在发送…"),
        PENDING_QUEUED => ("대기열에 등록됨", "Queued", "已排队"),
        PENDING_REVIEW_REQUIRED => ("전송 확인 필요", "Review required", "需要确认"),
        PENDING_RETRY => ("재시도", "Retry", "重试"),
        AUTOCOMPLETE_FILES => ("워크스페이스 파일", "Workspace files", "工作区文件"),
        AUTOCOMPLETE_COMMANDS => ("명령 및 스킬", "Commands and skills", "命令和技能"),
        AUTOCOMPLETE_LOADING => ("검색 중…", "Searching…", "正在搜索…"),
        AUTOCOMPLETE_EMPTY => ("일치하는 항목 없음", "No matches", "没有匹配项"),
        AUTOCOMPLETE_SKILL_BADGE => ("스킬", "Skill", "技能"),
        AUTOCOMPLETE_CMD_BADGE => ("명령", "Command", "命令"),
        SLASH_MODEL_DESC => ("모델 또는 사고 수준 전환", "Switch model or thinking level", "切换模型或思考级别"),
        SLASH_COMPACT_DESC => ("대화 컨텍스트 압축", "Compact conversation context", "压缩对话上下文"),
        SLASH_CLEAR_DESC => ("현재 대화 비우기", "Clear current conversation", "清除当前对话"),
        SLASH_REVIEW_DESC => ("현재 변경 사항 리뷰", "Review current changes", "审阅当前更改"),
        SLASH_INIT_AGENTS_DESC => ("AGENTS.md 지침 초기화", "Initialize AGENTS.md instructions", "初始化 AGENTS.md 指令"),
        SLASH_STATUS_DESC => ("세션 설정 및 토큰 사용량 보기", "Show session configuration and token usage", "显示会话配置和 Token 用量"),
        SLASH_PERMISSIONS_DESC => ("샌드박스 승인 모드 변경", "Adjust sandbox approval mode", "调整沙盒审批模式"),
        SLASH_DIFF_DESC => ("미커밋 Git 변경 사항 확인", "Inspect uncommitted git diff", "查看未提交的 Git 更改"),
        SLASH_PLAN_DESC => ("실행 전 단계별 계획 수립", "Plan step-by-step before execution", "在执行前制定分步计划"),
        SLASH_BOOST_DESC => ("다각도 심층 교차 검증", "Deep multi-perspective verification", "多角度深度验证"),
        SLASH_GOAL_DESC => ("목표 완료까지 자율 실행", "Thorough autonomous goal execution", "自主执行直至完成目标"),
        SLASH_UNDO_DESC => ("마지막 턴 되돌리기", "Undo the last turn", "撤销上一轮"),
        SLASH_REDO_DESC => ("되돌린 턴 다시 적용", "Redo an undone turn", "重做已撤销的一轮"),
        SLASH_SHARE_DESC => ("현재 세션 공유", "Share current session", "分享当前会话"),
        SLASH_INIT_CLAUDE_DESC => ("CLAUDE.md 가이드 초기화", "Initialize CLAUDE.md codebase guide", "初始化 CLAUDE.md 代码库指南"),
        SLASH_COST_DESC => ("세션 토큰 사용량 보기", "Show session token usage", "显示会话 Token 用量"),
        SLASH_DOCTOR_DESC => ("설치 및 연결 상태 점검", "Check installation health", "检查安装状态"),
        SLASH_THINKING_DESC => ("추론(사고) 강도 변경", "Switch thinking level", "切换思考级别"),
        SLASH_TREE_DESC => ("세션 분기 트리 탐색", "Navigate session branch tree", "浏览会话分支树"),
        SLASH_FORK_DESC => ("현재 지점에서 새 세션으로 분기", "Fork a new session from here", "从此处创建新的会话分支"),
        SLASH_SESSION_DESC => ("세션 정보 및 사용량 보기", "Show session info and usage", "显示会话信息与用量"),
        SLASH_SETTINGS_DESC => ("에이전트 설정 열기", "Open agent settings", "打开智能体设置"),
        SLASH_RELOAD_DESC => ("확장·스킬·프롬프트 다시 불러오기", "Reload extensions, skills, and prompts", "重新加载扩展、技能和提示词"),
        FIND_PLACEHOLDER => ("채팅에서 검색", "Search in chat", "在对话中搜索"),
        FIND_NO_MATCH => ("0건", "0", "0"),
        FIND_COUNT => ("{cur}/{total}", "{cur}/{total}", "{cur}/{total}"),
        EARLIER_HISTORY_CAP => ("최근 {n}개 항목까지만 채팅에 표시됩니다.", "Showing the latest {n} items.", "仅显示最新的 {n} 个项目。"),
        SWITCH_TO_CHAT => ("채팅 보기로 전환", "Switch to Chat view", "切换到对话视图"),
        QUEUED_N => ("대기 중 ({n})", "Queued ({n})", "已排队（{n}）"),
        QUEUE_HINT => ("대기열 추가", "Queue", "加入队列"),
        STEER_HINT => ("즉시 개입", "Steer", "立即发送"),
        REMOVE_QUEUED => ("대기 메시지 취소", "Remove queued prompt", "移除已排队的提示词"),
        RUN_CHANGED_FILES => ("파일 {files}개 변경 (+{added} -{deleted})", "Changed {files} file(s) (+{added} -{deleted})", "更改了 {files} 个文件（+{added} -{deleted}）"),
        UNREAD_DIVIDER => ("새 메시지", "New", "新消息"),
        SWITCH_ACCOUNT => ("계정 전환", "Switch account", "切换账号"),
        LIMIT_TITLE_USAGE => ("{agent} 사용량 한도에 도달했습니다", "{agent} usage limit reached", "{agent} 已达到使用上限"),
        LIMIT_TITLE_WEEKLY => ("{agent} 주간 한도에 도달했습니다", "{agent} weekly limit reached", "{agent} 已达到每周上限"),
        LIMIT_TITLE_EXTRA => ("{agent} 추가 사용량 한도에 도달했습니다", "{agent} extra usage limit reached", "{agent} 已达到额外用量上限"),
        LIMIT_RESET_UNKNOWN => ("초기화 시각 알 수 없음", "Reset time unknown", "重置时间未知"),
        LIMIT_CAN_CONTINUE_AT => ("{time}에 계속 가능", "Can continue at {time}", "可在 {time} 继续"),
        LIMIT_CONTINUES_AT => ("{time}에 계속", "Continues at {time}", "将于 {time} 继续"),
        LIMIT_TURN_ON_AUTO => ("초기화 시 자동 계속", "Continue automatically at reset", "额度重置后自动继续"),
        LIMIT_CANCEL_AT => ("{time}에 계속하지 않기", "Don't continue at {time}", "不要在 {time} 继续"),
        LIMIT_AGENT => ("에이전트", "Agent", "智能体"),
        AUTO_CONTINUE_PROMPT => ("중단된 곳부터 이어서 진행해 주세요.", "Continue from where you stopped.", "请从你中断的地方继续。"),
        ORCHESTRATION_SENDER => ("Krill 오케스트레이션", "Krill orchestration", "Krill 编排"),
        ORCH_MAIL_LABEL => ("워커 알림", "Worker update", "工作者更新"),
        ORCH_MAIL_SUMMARY_ONE => ("워커 알림 · {item} ({kind})", "Worker update · {item} ({kind})", "工作者更新 · {item}（{kind}）"),
        ORCH_MAIL_SUMMARY_MANY => ("워커 알림 {n}건 · {first} 외 {rest}건", "{n} worker updates · {first} +{rest} more", "共 {n} 条工作者更新 · {first}，以及另外 {rest} 条"),
        ORCH_MAIL_SUMMARY_PLAIN => ("워커 알림 · {worker} ({kind})", "Worker update · {worker} ({kind})", "工作者更新 · {worker}（{kind}）"),
        ORCH_MAIL_SUMMARY_GENERIC => ("워커 알림", "Worker notification", "工作者通知"),
        ORCH_KIND_DONE => ("완료", "done", "完成"),
        ORCH_KIND_QUESTION => ("질문", "question", "问题"),
        ORCH_KIND_ESCALATION => ("에스컬레이션", "escalation", "升级请求"),
        ORCH_KIND_DECISION => ("결정 요청", "decision", "决策请求"),
        ORCH_KIND_UPDATE => ("업데이트", "update", "更新"),
        PLAIN_TEXT => ("텍스트", "Text", "文字"),
        TOOL_NOT_CONFIGURED => ("도구 `{name}`이 이 봇에 설정되어 있지 않습니다", "Tool `{name}` is not configured on this bot", "此机器人未配置工具 `{name}`"),
        ATTACH_LIMIT_EXCEEDED => ("첨부 파일은 한 번에 최대 {limit}개까지 추가할 수 있습니다", "Up to {limit} attachments per message", "每条消息最多可添加 {limit} 个附件"),
        ATTACH_UNREADABLE => ("첨부 파일을 읽을 수 없습니다: {name}", "Could not read attachment: {name}", "无法读取附件：{name}"),
        FIND_PREV => ("이전 결과", "Previous match", "上一个结果"),
        FIND_NEXT => ("다음 결과", "Next match", "下一个结果"),
        FIND_CLOSE => ("검색 닫기", "Close search", "关闭搜索"),
        MORE_OPTIONS => ("더 보기", "More options", "更多选项"),
        WORKER_STARTING => ("시작 중", "Starting", "正在启动"),
        PENDING_DISMISS => ("닫기", "Dismiss", "关闭"),
        SLASH_NEW_DESC => ("새 대화 시작", "Start a new conversation", "开始新对话"),
        SHORT_AGO_NOW => ("방금", "now", "刚刚"),
        SHORT_AGO_MINUTES => ("{n}분", "{n}m", "{n}分"),
        SHORT_AGO_HOURS => ("{n}시간", "{n}h", "{n}小时"),
        SHORT_AGO_DAYS => ("{n}일", "{n}d", "{n}天"),
        SHORT_AGO_WEEKS => ("{n}주", "{n}w", "{n}周"),
        SHORT_AGO_MONTHS => ("{n}개월", "{n}mo", "{n}个月"),
        SHORT_AGO_YEARS => ("{n}년", "{n}y", "{n}年"),
        MANAGE_ACCOUNTS => ("계정 관리…", "Manage accounts…", "管理账户…"),
        ADD_ACCOUNT => ("계정 추가…", "Add account…", "添加账号…"),
        PLAN_APPROVAL_BADGE => ("계획 승인", "Plan approval", "计划审批"),
        OTHER_OPTION_PLACEHOLDER => ("직접 입력…", "Other…", "其他…"),
        OTHER_SUBMIT => ("전송", "Send", "发送"),
        // Domain B (Wave 2B): central bot chat, composer, footer, worker dock, interactive cards.
        CONTEXT_CLEARED => ("컨텍스트 지워짐", "Context cleared", "上下文已清除"),
        BOT_FIRST_SUBTITLE => ("새 봇 · {agent} 실행", "Your new bot · runs your {agent}", "你的新机器人 · 由你的 {agent} 驱动"),
        BOT_FIRST_STEP_CREATE => ("봇 만들기", "Create bot", "创建机器人"),
        BOT_FIRST_STEP_START => ("{agent} 시작", "Start {agent}", "启动 {agent}"),
        BOT_FIRST_STEP_REPLY => ("첫 메시지", "First message", "首条消息"),
        BOT_HOW_TO_ASK_HINT => ("무엇을 도와드릴까요? 작업, 조사, 자동화를 바로 요청해 보세요.", "What should we work on? Ask for a task, research, or an automation.", "想处理什么？可以让它执行任务、开展调研或设置自动化。"),
        WORKER_AUTO_CLOSE_TITLE => ("임시 워커 · {time} 후 자동 종료", "Temporary worker · closes in {time}", "临时工作者 · {time} 后关闭"),
        WORKER_AUTO_CLOSE_DONE => ("임시 워커 · 곧 자동 종료됩니다", "Temporary worker · closing soon", "临时工作者 · 即将关闭"),
        WORKER_KEEP_OPEN => ("계속 열어두기", "Keep open", "保持打开"),
        LIMIT_CONTINUE_NOW => ("계속", "Continue", "继续"),
        LIMIT_SWITCHED_READY => ("계정이 전환되었습니다 · 바로 계속할 수 있습니다", "Account switched · ready to continue", "账户已切换 · 可以继续"),
        LIMIT_COPY_ERROR => ("오류 복사", "Copy error", "复制错误"),
        LIMIT_AUTO_SETTINGS => ("자동 계속 설정…", "Auto-continue settings…", "自动继续设置…"),
        RETRY_TURN => ("다시 시도", "Retry", "重试"),
        SIDE_CHAT_PILL => ("사이드 채팅", "Side chat", "支线聊天"),
        EDIT_QUEUED => ("수정", "Edit", "编辑"),
        QUEUED_SEND_NOW => ("전송", "Send", "发送"),
        WORKER_DOCK_COUNT_ONE => ("워커 1개 활성", "1 active worker", "1 个活跃工作者"),
        WORKER_DOCK_COUNT_MANY => ("워커 {n}개 활성", "{n} active workers", "{n} 个活跃工作者"),
        WORKER_DOCK_EMPTY => ("활성 워커 없음", "0 active workers", "0 个活跃工作者"),
        WORKER_DOCK_STOP_ALL => ("중지", "Stop", "停止"),
        WORKER_DOCK_CLEAR_ALL => ("모두 지우기", "Clear all", "全部清除"),
        WORKER_STATE_STOPPED => ("중지됨", "Stopped", "已停止"),
        WORKER_STATE_RUNNING => ("실행 중", "Running", "运行中"),
        WORKER_STATE_WAITING => ("응답 대기", "Waiting", "等待中"),
        WORKER_STATE_FAILED => ("실패", "Failed", "失败"),
        WORKER_STATE_DONE => ("완료", "Done", "完成"),
        QUESTION_STEP_OF => ("{cur} / {total}", "{cur} of {total}", "第 {cur} 题，共 {total} 题"),
        QUESTION_PREV => ("이전 질문", "Previous question", "上一个问题"),
        QUESTION_NEXT => ("다음 질문", "Next question", "下一个问题"),
        QUESTION_SKIP => ("건너뛰기", "Skip", "跳过"),
        QUESTION_NEXT_BTN => ("다음", "Next", "下一步"),
        QUESTION_CANCEL => ("취소", "Cancel", "取消"),
        QUESTION_ANSWERED => ("응답됨", "Answered", "已回答"),
        APPROVAL_REASON => ("사유", "Reason", "原因"),
        APPROVAL_NEEDS_ACCESS => ("접근 필요", "Needs access to", "需要访问的路径"),
        APPROVAL_OPEN_TERM => ("터미널에서 열기", "Open in Terminal", "在终端中打开"),
        AGY_PROGRAM_YOUR => ("내 agy", "Your agy", "你的 agy"),
        AGY_PROGRAM_YOUR_VER => ("내 agy · v{version}", "Your agy · v{version}", "你的 agy · v{version}"),
        AGY_AUTH_TITLE => ("Antigravity 로그인 방식", "Antigravity signs in with", "Antigravity 登录方式"),
        AGY_AUTH_ITEM => ("agy 자체 로그인", "agy's own login", "agy 自带登录"),
        AGY_AUTH_HINT => ("이 채팅은 이 호스트의 Antigravity CLI로 실행됩니다.", "This chat runs the Antigravity CLI on this host.", "此对话在此主机上运行 Antigravity CLI。"),
        AGY_AUTH_RUNS_ON => ("실행 환경: {program}", "Runs on: {program}", "运行于：{program}"),
        AGY_AUTH_SETTINGS => ("로그인 설정…", "Sign-in settings…", "登录设置…"),
        RESUME_SEARCH_TITLE => ("세션 이어하기 검색", "Resume session search", "搜索要恢复的会话"),
        RESUME_SEARCH_PLACEHOLDER => ("이전 세션 검색…", "Search previous sessions…", "搜索以前的会话…"),
        RESUME_TOAST_TITLE => ("이전 세션에서 이어서 진행할 수 있습니다", "Ready to resume previous session", "可以恢复上一个会话"),
        RESUME_TOAST_BTN => ("이어하기", "Resume", "恢复"),
        AUTOMATION_RESULT_LABEL => ("자동화 결과", "Automation result", "自动化结果"),
        AUTOMATION_WAIT_LABEL => ("대기 중", "Waiting", "等待中"),
        BOT_CREATED_LABEL => ("새 봇 생성됨", "Created bot", "已创建机器人"),
        TYPED_BY_LABEL => ("입력: {name}", "Typed by {name}", "由 {name} 输入"),
        CONNECTOR_ASKER_LABEL => ("{source} · {name}", "{source} · {name}", "{source} · {name}"),
        CARD_CONNECTOR_HEADING => ("커넥터", "Connector", "连接器"),
        CARD_CONNECTOR_CONNECT => ("{service} 연결", "Connect {service}", "连接 {service}"),
        CARD_CONNECTOR_CONNECTED => ("연결됨", "Connected", "已连接"),
        CARD_GOOGLE_HEADING => ("Google 연결", "Google", "Google"),
        CARD_GOOGLE_CONNECT => ("Google 연결", "Connect Google", "连接 Google"),
        CARD_TOOL_ADDED => ("도구 추가됨", "Added tool", "已添加工具"),
        CARD_TOOL_REMOVED => ("도구 제거됨", "Removed tool", "已移除工具"),
        CARD_TOOL_REMOVE => ("제거", "Remove", "移除"),
        CARD_WEBHOOK_HEADING => ("웹훅 설정", "Webhook setup", "Webhook 设置"),
        CARD_WEBHOOK_COPY_URL => ("URL 복사", "Copy URL", "复制网址"),
        CARD_WEBHOOK_READY => ("준비됨", "Ready", "就绪"),
        CARD_IMPORT_PLAN_HEADING => ("봇 가져오기 계획", "Import bot", "导入机器人"),
        CARD_IMPORT_CONFIRM => ("가져오기", "Import", "导入"),
        CARD_IMPORT_DONE_HEADING => ("봇 가져오기 완료", "Bot imported", "已导入机器人"),
        CARD_SIGNIN_HEADING => ("로그인 필요", "Sign in required", "需要登录"),
        CARD_SIGNIN_BTN => ("로그인", "Sign in", "登录"),
        // Delta merge (bench-c-chat-ux): worker dock retention/clear, temp worker countdown,
        // side chat pill UX, cross-message lightbox, selection quote.
        WORKER_DOCK_NEEDS_YOU => ("확인 필요 {n}개", "{n} needs you", "{n} 项需要你处理"),
        WORKER_DOCK_FAILED => ("실패 {n}개", "{n} failed", "{n} 项失败"),
        WORKER_DOCK_CLEAR => ("지우기", "Clear", "清除"),
        WORKER_DOCK_STATE_NEEDS_YOU => ("확인 필요", "Needs you", "需要你处理"),
        WORKER_DOCK_STATE_IDLE => ("대기", "Idle", "空闲"),
        WORKER_DOCK_EXPAND => ("워커 목록 펼치기", "Expand workers", "展开工作者"),
        WORKER_DOCK_COLLAPSE => ("워커 목록 접기", "Collapse workers", "折叠工作者"),
        TEMP_WORKER_RUNNING => ("임시 워커 · 완료 후 2분 뒤 자동으로 닫힙니다", "Temporary worker · Closes 2 minutes after it finishes", "临时工作者 · 完成后 2 分钟关闭"),
        TEMP_WORKER_FINISHED => ("임시 워커 완료 · {countdown} 후 닫힘", "Temporary worker finished · Closes in {countdown}", "临时工作者已完成 · {countdown} 后关闭"),
        TEMP_WORKER_CLOSING_SOON => ("임시 워커 완료 · 곧 닫힘", "Temporary worker finished · Closing soon", "临时工作者已完成 · 即将关闭"),
        SIDE_CHAT_PLACEHOLDER => ("사이드 질문을 입력하세요…", "Ask a side question…", "提出支线问题…"),
        SIDE_CHAT_DISMISS => ("사이드 채팅 해제", "Dismiss side chat", "关闭支线聊天"),
        SIDE_CHAT_UNSUPPORTED_NOTICE => ("사이드 채팅(/btw)은 터미널 보기에서만 지원됩니다. 터미널로 전환해 사용해 주세요.", "Side chat (/btw) is only supported in Terminal view. Switch to Term to use it.", "支线聊天（/btw）仅在终端视图中受支持。请切换到终端以使用。"),
        AUTH_REQUIRED_TITLE => ("로그인이 필요합니다", "Sign-in required", "需要登录"),
        AUTH_REQUIRED_BODY => ("{agent} 인증이 필요합니다. 터미널에서 로그인을 완료해 주세요.", "{agent} requires sign-in. Complete login in Terminal to continue.", "{agent} 需要登录。请在终端中完成登录后继续。"),
        PERMISSION_CHIP_LABEL => ("권한 모드: {mode}", "Permission mode: {mode}", "权限模式：{mode}"),
        MODEL_CHIP_LABEL => ("모델 선택: {model}", "Select model: {model}", "选择模型：{model}"),
        EFFORT_CHIP_LABEL => ("사고 수준 선택: {effort}", "Select thinking level: {effort}", "选择思考级别：{effort}"),
        SLASH_BTW_DESC => ("흐름을 끊지 않고 사이드 질문하기", "Ask a quick side question", "提出一个快速的支线问题"),
        SLASH_SIDE_DESC => ("현재 대화에서 사이드 질문하기", "Ask a side question", "顺便问个问题"),
        IMAGE_LOAD_FAILED_NAMED => ("{name}을(를) 불러올 수 없습니다.", "Couldn't load {name}", "无法加载 {name}"),
        ADD_TO_CHAT => ("채팅에 추가", "Add to chat", "添加到聊天"),
        // Rich native chat: turn diff summary, follow-up suggestion chips, inline visuals.
        TURN_DIFF_FILES_CHANGED_ONE => ("파일 1개 변경됨", "1 file changed", "更改了 1 个文件"),
        TURN_DIFF_FILES_CHANGED_MANY => ("파일 {n}개 변경됨", "{n} files changed", "更改了 {n} 个文件"),
        TURN_DIFF_EXPAND_TIP => ("변경된 파일 목록 펼치기", "Expand changed files", "展开已更改的文件"),
        TURN_DIFF_COLLAPSE_TIP => ("변경된 파일 목록 접기", "Collapse changed files", "折叠已更改的文件"),
        TURN_DIFF_OPEN_FILE_TIP => ("파일 열기", "Open file", "打开文件"),
        TURN_DIFF_CREATED_BADGE => ("신규", "New", "新增"),
        SUGGESTIONS_ARIA_LABEL => ("추천 후속 프롬프트", "Suggested follow-up prompts", "建议的后续提示词"),
        QUESTION_OUTLINE => ("질문 목차", "Question outline", "问题大纲"),
        SHOW_DETAILS_MODE => ("상세 보기로 전환", "Switch to detailed view", "切换到详细视图"),
        SHOW_SIMPLE_MODE => ("일반 보기로 전환", "Switch to simple view", "切换到简洁视图"),
        SHOW_TABLE => ("원본 표 보기", "Show original table", "显示原始表格"),
        SHOW_COMPARISON => ("그래프로 보기", "Show chart", "显示图表"),
        SHOW_REPLY => ("전체 답변 보기", "Show full reply", "显示完整回复"),
        HIDE_REPLY => ("요약만 보기", "Show summary", "显示摘要"),
        SHOW_CODE => ("코드 보기", "Show code", "显示代码"),
        HIDE_CODE => ("코드 접기", "Hide code", "隐藏代码"),
        REPLY_ACTIONS => ("응답 메뉴", "Response actions", "回复操作"),
        WORK_HISTORY => ("작업 기록", "Activity", "活动"),
        WORK_ERRORS => ("중간 오류 {n}건", "{n} tool errors", "{n} 个工具错误"),
        WORK_READ => ("자료를 확인하고 있어요", "Reviewing the material", "正在审阅材料"),
        WORK_SEARCH => ("관련 자료를 찾고 있어요", "Looking for relevant information", "正在查找相关信息"),
        WORK_EDIT => ("변경 사항을 적용하고 있어요", "Applying changes", "正在应用更改"),
        WORK_PLAN => ("작업 순서를 정리하고 있어요", "Updating the plan", "更新计划"),
        WORK_AGENT => ("다른 에이전트와 함께 작업하고 있어요", "Working with another agent", "正在与其他智能体协作"),
        WORK_TOOL => ("작업을 실행하고 있어요", "Running a task", "正在运行任务"),
        // v0.5.20 structured-first bots: hairline dividers, in-place switching, takeover, streaming, prompts.
        HARNESS_SWITCH_DEFAULT => ("에이전트 전환됨", "Agent switched", "已切换智能体"),
        AGENT_SWITCH_PICKER_TITLE => ("에이전트 전환", "Switch agent", "切换智能体"),
        AGENT_SWITCH_CHIP_LABEL => ("에이전트: {agent}", "Agent: {agent}", "智能体：{agent}"),
        AGENT_SWITCH_STAGED => ("다음 턴: {target}", "Next turn: {target}", "下一轮：{target}"),
        AGENT_SWITCH_STAGED_NOTICE => ("현재 턴이 끝나면 {target}로 전환됩니다.", "Will switch to {target} after the current turn.", "当前轮次结束后将切换到 {target}。"),
        AGENT_SWITCH_DONE_NOTICE => ("{agent}로 전환했습니다. 대화 기록은 유지됩니다.", "Switched to {agent}. Conversation history is preserved.", "已切换到 {agent}。对话历史已保留。"),
        AGENT_SWITCH_UNSUPPORTED => ("에이전트 전환은 최신 데몬에서 지원됩니다.", "In-place agent switching requires a newer daemon.", "就地切换智能体需要更新版本的守护进程。"),
        TAKEOVER_BUSY_TITLE => ("에이전트가 아직 응답하는 중입니다", "Agent is still working", "智能体仍在工作"),
        TAKEOVER_BUSY_DESC => ("진행 중인 턴을 중단하고 터미널로 전환할까요?", "Interrupt the active turn and switch to terminal?", "要中断当前轮次并切换到终端吗？"),
        TAKEOVER_FORCE_BTN => ("중단하고 터미널 열기", "Interrupt and open terminal", "中断并打开终端"),
        STREAMING_THINKING => ("생각하는 중", "Thinking", "思考"),
        STREAMING_REPLYING => ("응답 작성 중", "Replying", "正在回复"),
        STRUCTURED_PROMPT_APPROVE => ("승인", "Approve", "批准"),
        STRUCTURED_PROMPT_DENY => ("거부", "Deny", "拒绝"),
        STRUCTURED_PROMPT_SUBMIT => ("응답 전송", "Submit", "提交"),
        STRUCTURED_PROMPT_ANSWER_PLACEHOLDER => ("답변을 입력하세요…", "Type your answer…", "输入你的回答…"),
        STRUCTURED_PROMPT_CUSTOM_PLACEHOLDER => ("직접 답변 입력…", "Or type a custom answer…", "或输入自定义回答…"),
        WORK_RESULT => ("결과를 정리하고 있어요", "Preparing the reply", "正在准备回复"),
        REPLY_FAILED => ("요청을 완료하지 못했어요", "The request could not be completed", "无法完成请求"),
        SUGGESTION_CALC => ("계산 근거를 보여줘", "Show how you calculated this", "说明计算过程"),
        SUGGESTION_LOSS => ("손실이 난 이유를 설명해줘", "Explain what caused the loss", "解释造成损失的原因"),
        SUGGESTION_COMPARE => ("비교 기준을 설명해줘", "Explain the comparison criteria", "说明比较标准"),
        SUGGESTION_SHORTEN => ("더 짧게 다듬어줘", "Make it more concise", "再简洁一些"),
        SUGGESTION_CHANGES => ("바뀐 부분만 보여줘", "Show just what changed", "只显示更改的内容"),
        SUGGESTION_RUN_TESTS => ("테스트 실행해줘", "Run tests", "运行测试"),
        SUGGESTION_REVIEW_DIFF => ("변경사항 검토해줘", "Review diff", "审阅差异"),
        SUGGESTION_COMMIT_CHANGES => ("변경사항 커밋해줘", "Commit changes", "提交更改"),
        SUGGESTION_FIX_TESTS => ("실패한 테스트 고쳐줘", "Fix failing tests", "修复失败的测试"),
        SUGGESTION_EXPLAIN_ROOT_CAUSE => ("근본 원인 설명해줘", "Explain root cause", "解释根本原因"),
        SUGGESTION_VERIFY_FIX => ("수정 사항 다시 검증해줘", "Re-run verification", "重新运行验证"),
        SUGGESTION_PROCEED_PLAN => ("이 계획대로 진행해줘", "Proceed with this plan", "按此计划继续"),
        SUGGESTION_SHOW_ALTERNATIVES => ("다른 대안도 보여줘", "Show alternatives", "显示其他备选方案"),
        SUGGESTION_SUMMARIZE_NEXT => ("다음 단계 정리해줘", "Summarize next steps", "总结后续步骤"),
        SUGGESTION_ADD_TESTS => ("테스트 코드 추가해줘", "Add tests", "添加测试"),
        SUGGESTION_EXPLAIN_CODE => ("핵심 동작 설명해줘", "Explain how it works", "解释其工作方式"),
        VISUAL_CHART_LABEL => ("차트", "Chart", "图表"),
        VISUAL_DIAGRAM_LABEL => ("다이어그램", "Diagram", "图表"),
        VISUAL_PREVIEW_LABEL => ("시각 미리보기", "Visual preview", "可视化预览"),
        VISUAL_VIEW_VISUAL => ("시각 보기", "Visual", "可视化"),
        VISUAL_VIEW_SOURCE => ("소스 보기", "Source", "来源"),
        VISUAL_OPEN_ARTIFACTS => ("아티팩트에서 열기", "Open in Artifacts", "在产物中打开"),
        VISUAL_COPY_SOURCE => ("소스 복사", "Copy source", "复制源代码"),
        VISUAL_NODES_EDGES => ("노드 {nodes}개 · 연결 {edges}개", "{nodes} nodes · {edges} edges", "{nodes} 个节点 · {edges} 条边"),
        VISUAL_SERIES_ITEMS => ("{n}개 항목", "{n} items", "{n} 个项目"),
        VISUAL_EMPTY_PREVIEW => ("미리보기할 항목이 없습니다", "Nothing to preview", "没有可预览的内容"),
        VISUAL_HTML_SUMMARY => ("HTML/SVG 시각 자료 ({lines}줄)", "HTML/SVG visual ({lines} lines)", "HTML/SVG 可视化内容（{lines} 行）"),
        NO_AGENT_TITLE => ("실행 중인 에이전트가 없습니다", "No agent running", "没有正在运行的智能体"),
        NO_AGENT_SUBTITLE => ("사용할 에이전트를 선택해 바로 시작하거나, 아래에서 에이전트를 고른 뒤 메시지를 보내세요.", "Pick an agent to launch here, or select one below and send your first message.", "在此选择要启动的智能体，或从下方选择一个并发送首条消息。"),
        NO_AGENT_NONE_INSTALLED => ("설치된 에이전트 CLI를 찾지 못했습니다. 터미널로 전환하거나 설정에서 에이전트를 설치해 주세요.", "No installed agent CLI was found. Switch to Terminal or install an agent in Settings.", "未找到已安装的智能体 CLI。请切换到终端，或在设置中安装智能体。"),
        NO_AGENT_NONE_INSTALLED_SHORT => ("설치된 에이전트가 없습니다", "No installed agents found", "未找到已安装的智能体"),
        NO_AGENT_SUBMIT_BLOCKED => ("실행할 에이전트를 먼저 선택하거나 터미널로 전환하세요.", "Select an agent to start or switch to Terminal before sending.", "发送前请选择要启动的智能体，或切换到终端。"),
        SWITCH_TO_TERMINAL => ("터미널로 전환", "Switch to Terminal", "切换到终端"),
        PROVIDER_PICKER_TITLE => ("에이전트 선택", "Select agent", "选择智能体"),
        PROVIDER_CHIP_LABEL => ("에이전트 선택: {provider}", "Select agent: {provider}", "选择智能体：{provider}"),
        START_AND_SEND => ("{agent} 시작 후 전송", "Start {agent} and send", "启动 {agent} 并发送"),
        SHOW_ORIGINAL_THINKING => ("원문 보기", "Show original", "显示原文"),
        SHOW_TRANSLATED_THINKING => ("번역 보기", "Show translation", "显示翻译"),
        THINKING_TRANSLATED_BADGE => ("번역됨", "Translated", "已翻译"),
    }
    updater_relaunch {
        ROLLBACK_DONE_TITLE => ("업데이트 실패로 이전 버전으로 롤백했습니다", "Update failed; restored the previous version", "更新失败；已恢复上一版本"),
        ROLLBACK_DONE_DETAIL => ("Krill {to} 실행 확인에 실패해 이전 버전({from})으로 복원했습니다.\n사유: {reason}", "Krill {to} failed its launch check; restored version {from}.\nReason: {reason}", "Krill {to} 未通过启动检查；已恢复版本 {from}。\n原因：{reason}"),
        OK_BUTTON => ("확인", "OK", "确定"),
        CARD_READY_TITLE => ("설치 준비 완료", "Ready to Install", "准备安装"),
        CARD_READY_BODY => ("Krill v{version} 다운로드가 완료되었습니다. 준비되면 재시작하세요.", "Krill v{version} is downloaded. Restart when you're ready.", "Krill v{version} 已下载。准备好后请重启。"),
        CARD_READY_SUBTITLE => ("업데이트 중에도 터미널 세션은 끊기지 않습니다.", "Your terminal sessions won't be interrupted during the update.", "更新期间您的终端会话不会中断"),
        UPDATE_ERR_CONFIG => ("업데이트 설정 오류: {detail}", "Updater config error: {detail}", "更新器配置错误：{detail}"),
        UPDATE_ERR_MANIFEST => ("업데이트 정보가 올바르지 않습니다: {detail}", "Invalid update manifest: {detail}", "更新清单无效：{detail}"),
        UPDATE_ERR_URL => ("업데이트 주소가 올바르지 않습니다: {detail}", "Invalid update URL: {detail}", "更新 URL 无效：{detail}"),
        UPDATE_ERR_VERSION => ("업데이트 버전이 올바르지 않습니다: {detail}", "Invalid update version: {detail}", "更新版本无效：{detail}"),
        UPDATE_ERR_DOWNGRADE => ("낮은 버전으로는 업데이트할 수 없습니다(현재 {current}, 제공 {offered})", "Downgrade refused (current {current}, offered {offered})", "已拒绝降级（当前 {current}，提供 {offered}）"),
        UPDATE_ERR_PROTOCOL => ("v{version} 업데이트에는 데몬 프로토콜 {required} 이상이 필요합니다(현재 {supported})", "Update v{version} requires daemon protocol {required} or newer (current {supported})", "更新 v{version} 需要守护进程协议 {required} 或更高版本（当前 {supported}）"),
        UPDATE_ERR_ROLLOUT => ("순차 배포 대상이 아닙니다(rollout {pct}%)", "Not in the rollout cohort (rollout {pct}%)", "不在逐步发布范围内（发布进度 {pct}%）"),
        UPDATE_SKIP_ROLLED_BACK => ("v{version}은 시작 확인에 실패해 롤백되어 자동 업데이트에서 건너뜁니다. 업데이트 확인을 누르면 다시 시도합니다", "v{version} rolled back after a failed launch check, so automatic updates skip it. Check for updates to try again", "v{version} 在启动检查失败后已回滚，因此自动更新会跳过它。检查更新可再次尝试"),
        UPDATE_ERR_SIGNATURE => ("업데이트 서명 검증에 실패했습니다", "Update signature verification failed", "更新签名验证失败"),
        UPDATE_ERR_SHA256 => ("업데이트 파일 검증에 실패했습니다(무결성 불일치)", "Update file integrity check failed (sha256 mismatch)", "更新文件完整性检查失败（sha256 不匹配）"),
        UPDATE_ERR_CODESIGN => ("업데이트 코드서명 검증에 실패했습니다: {detail}", "Update code signature verification failed: {detail}", "更新代码签名验证失败：{detail}"),
        UPDATE_ERR_BUNDLE => ("업데이트 번들이 올바르지 않습니다: {detail}", "Invalid update bundle: {detail}", "更新包无效：{detail}"),
        UPDATE_ERR_NETWORK => ("업데이트 다운로드에 실패했습니다: {detail}", "Update download failed: {detail}", "更新下载失败：{detail}"),
        UPDATE_ERR_UNPACK => ("업데이트 압축 해제에 실패했습니다: {detail}", "Update unpack failed: {detail}", "更新解压失败：{detail}"),
        UPDATE_ERR_BACKUP => ("롤백용 백업이 없습니다", "No backup bundle found for rollback", "未找到用于回滚的备份包"),
        UPDATE_ERR_JOURNAL => ("업데이트 기록이 없어 백업을 확인할 수 없습니다. 롤백하지 않았습니다", "No update journal to verify the backup; rollback was not performed", "没有用于校验备份的更新记录；未执行回滚"),
        UPDATE_ERR_DIR_NOT_WRITABLE => ("설치 폴더에 쓸 수 없습니다: {path}", "Install directory is not writable: {path}", "安装目录不可写：{path}"),
        UPDATE_ERR_IO => ("업데이트 중 파일 오류: {detail}", "Updater file error: {detail}", "更新器文件错误：{detail}"),
        REASON_INTERRUPTED => ("교체 중 중단됨", "Interrupted during bundle replacement", "替换应用包时被中断"),
        REASON_EXITED_EARLY => ("새 앱이 준비 신호 전에 종료됨({status})", "New app exited before ready ({status})", "新应用在就绪前退出（{status}）"),
        REASON_NO_READY_SIGNAL => ("새 앱이 {ms}ms 안에 준비 신호를 보내지 않음", "New app did not report ready within {ms}ms", "新应用未在 {ms}ms 内报告就绪"),
        REASON_OLD_APP_LINGERING => ("이전 앱이 종료되지 않아 교체 중단됨", "Old app did not exit; replacement aborted", "旧应用未退出；已中止替换"),
        CARD_RELEASE_NOTES => ("릴리스 노트", "Release notes", "发行说明"),
        CARD_MINIMIZE_TOOLTIP => ("상태바로 축소", "Minimize to status bar", "最小化到状态栏"),
        CARD_RESTART_BTN => ("재시작하여 업데이트", "Restart to Update", "重启即可更新"),
        CARD_RESTARTING_BTN => ("재시작 준비 중…", "Preparing restart…", "正在准备重启…"),
        CARD_RESTART_FAILED_TITLE => ("재시작 준비에 실패했습니다", "Could not prepare restart", "无法准备重启"),
        CARD_RETRY_BTN => ("다시 시도", "Try again", "重试"),
        CARD_RESTART_EXITED => ("앱이 종료되기 전에 재시작기가 종료되었습니다. 다시 시도해 주세요.", "The restart helper exited before the app closed. Try again.", "重启辅助程序在应用关闭前退出。请重试。"),
        CARD_PAYLOAD_CHANGED => ("준비된 업데이트가 변경되었습니다. 업데이트를 다시 확인해 주세요.", "The prepared update changed. Check for updates again.", "已准备的更新发生了变化。请再次检查更新。"),
        STATUS_READY_BADGE => ("↑ 업데이트 준비됨 v{version}", "↑ Update ready v{version}", "↑ 更新已就绪 v{version}"),
    }
    star_nag {
        TITLE => ("Krill이 도움이 되고 있나요?", "Enjoying Krill?", "喜欢 Krill 吗？"),
        BODY => ("GitHub 별 하나가 개발을 이어 가는 데 큰 힘이 됩니다.", "A GitHub star helps keep Krill going.", "在 GitHub 点个星标，帮助 Krill 持续发展。"),
        ONBOARDING_TITLE => ("온보딩 완료!", "Onboarding completed!", "入门流程已完成！"),
        ONBOARDING_BODY => ("Krill이 마음에 드신다면 GitHub 별표가 다른 개발자가 Krill을 발견하는 데 도움이 됩니다.", "If you’re enjoying Krill so far, a GitHub star helps other developers discover it.", "如果你目前喜欢 Krill，在 GitHub 点个星标能帮助更多开发者发现它。"),
        STAR => ("GitHub에 별 주기", "Star on GitHub", "在 GitHub 上点击 Star"),
        STARRING => ("별 주는 중…", "Starring…", "正在Star…"),
        OPEN_GITHUB => ("GitHub 열기", "Open GitHub", "打开 GitHub"),
        STARRED_ON_GITHUB => ("GitHub에 별표 표시됨", "Starred on GitHub", "感谢您的 Star"),
        HIDE => ("숨기기", "Hide", "隐藏"),
        LATER => ("나중에", "Later", "稍后"),
        THANKS => ("별 고맙습니다!", "Thanks for the star!", "感谢你的星标！"),
    }
    general {
        ERR_CLI_MISSING => ("krill CLI 실행 파일을 찾을 수 없습니다", "Could not find the krill CLI binary", "找不到 krill CLI 可执行文件"),
        CONTROL_UNAVAILABLE => ("현재 사용할 수 없음", "Currently unavailable", "当前不可用"),
        HASH => ("SHA-256 {hash}", "SHA-256 {hash}", "SHA-256 {hash}"),
        SETTINGS_MENU => ("설정…", "Settings…", "设置…"),
        QUIT => ("Krill 종료", "Quit Krill", "退出 Krill"),
        FILE => ("파일", "File", "文件"),
        VIEW => ("보기", "View", "视图"),
        NEW_WINDOW => ("새 창", "New window", "新建窗口"),
        NEW_TERMINAL => ("새 터미널", "New terminal", "新建终端"),
        CLOSE_PANE => ("칸 닫기", "Close pane", "关闭窗格"),
        CLOSE_TAB => ("탭 닫기", "Close Tab", "关闭标签页"),
        CLOSE_WINDOW => ("창 닫기", "Close window", "关闭窗口"),
        EDIT => ("편집", "Edit", "编辑"),
        UNDO => ("실행 취소", "Undo", "撤销"),
        REDO => ("다시 실행", "Redo", "重做"),
        CUT => ("잘라내기", "Cut", "剪切"),
        COPY_ITEM => ("복사", "Copy", "复制"),
        PASTE_ITEM => ("붙여넣기", "Paste", "粘贴"),
        SELECT_ALL_ITEM => ("모두 선택", "Select All", "全选"),
        SIDEBAR_TOGGLE => ("사이드바 토글", "Toggle Sidebar", "切换侧边栏"),
        PANEL_TOGGLE => ("오른쪽 패널 토글", "Toggle Right Panel", "切换右侧面板"),
        SHOW_MOBILE_BUTTON => ("Krill 모바일 버튼 표시", "Show Krill Mobile Button", "显示 Krill 移动端按钮"),
        ZOOM_IN_ITEM => ("확대", "Zoom In", "放大"),
        ZOOM_OUT_ITEM => ("축소", "Zoom Out", "缩小"),
        ZOOM_RESET_ITEM => ("실제 크기", "Actual Size", "实际大小"),
        FULLSCREEN_TOGGLE => ("전체 화면 전환", "Toggle Full Screen", "切换全屏"),
        WINDOW_MENU => ("창", "Window", "窗口"),
        MINIMIZE => ("최소화", "Minimize", "最小化"),
        ZOOM_WINDOW => ("확대/축소", "Zoom", "缩放"),
        BRING_ALL_FRONT => ("모두 앞으로 가져오기", "Bring All to Front", "前置全部窗口"),
        HELP => ("도움말", "Help", "帮助"),
        SHORTCUTS_HELP => ("단축키 보기", "View Keyboard Shortcuts", "查看键盘快捷键"),
        SEND_FEEDBACK => ("피드백 보내기…", "Send Feedback…", "发送反馈…"),
        HIDE_APP => ("Krill 가리기", "Hide Krill", "隐藏 Krill"),
        HIDE_OTHERS => ("다른 앱 가리기", "Hide Others", "隐藏其他"),
        SHOW_ALL => ("모두 보기", "Show All", "全部显示"),
        SETTINGS_HINT => (platform_text!("설정 (⌘,)", "설정 (Ctrl+,)"), platform_text!("Settings (⌘,)", "Settings (Ctrl+,)"), platform_text!("设置（⌘,）", "设置（Ctrl+,）")),
        DEFAULT => ("기본", "Default", "默认"),
        SEARCH => ("검색…", "Search…", "搜索..."),
        AGENT_CHOICE => ("에이전트 선택", "Choose agent", "选择智能体"),
        HIDDEN_WORKTREES => (".claude/worktrees 숨김", "Hide .claude/worktrees", "隐藏 .claude/worktrees"),
        YOLO => ("YOLO", "YOLO", "YOLO"),
        INFERRED => ("추정", "Estimated", "推断"),
    }
    open_in {
        FOLDER => ("폴더를 선택하세요", "Select a folder", "选择文件夹"),
        FAILED => ("{app} 열기 실패 (앱 설치를 확인하세요): {error}", "Could not open {app} (check that it is installed): {error}", "无法打开 {app}（请检查是否已安装）：{error}"),
        FINDER => ("Finder", "Finder", "访达"),
        FILE_EXPLORER => ("파일 탐색기", "File Explorer", "文件资源管理器"),
        FILE_MANAGER => ("파일 관리자", "File Manager", "文件管理器"),
    }
    recording {
        WARNING => (
            platform_text!(
                "기록 중단 · 키체인/기록 설정 확인",
                "기록 중단 · 자격 증명/기록 설정 확인"
            ),
            platform_text!(
                "Recording paused · Check Keychain and recording settings",
                "Recording paused · Check credential store and recording settings"
            ),
            platform_text!("录制已暂停 · 请检查钥匙串和录制设置", "录制已暂停 · 请检查凭据存储和录制设置"),
        ),
    }
    pull_request {
        OPEN => ("PR 열림", "PR Open", "PR 开放中"),
        DRAFT => ("PR 초안", "PR Draft", "PR 草稿"),
        MERGED => ("PR 병합됨", "PR Merged", "PR 已合并"),
        CLOSED => ("PR 닫힘", "PR Closed", "PR 已关闭"),
    }
    agent_history {
        TITLE => ("세션 히스토리", "Session history", "会话历史"),
        REFRESH => ("새로고침", "Refresh", "刷新"),
        RESUME => ("이어하기", "Resume", "恢复"),
        BUSY => ("처리 중…", "Loading…", "加载中…"),
        EMPTY => ("세션 기록이 없습니다", "No session history", "没有会话历史"),
        LIMITED => ("일부 기록만 표시됨 · 새로고침으로 다시 스캔", "Showing partial history · Refresh to rescan", "仅显示部分历史 · 刷新以重新扫描"),
        SKIPPED => ("읽을 수 없거나 지원하지 않는 기록은 건너뛰었습니다", "Unreadable or unsupported entries were skipped", "已跳过无法读取或不支持的条目"),
        OUTDATED => ("데몬 업데이트 필요", "Daemon update required", "需要更新守护进程"),
        SEARCH_PLACEHOLDER => ("대화 제목·요약·메시지 전문 검색…", "Search titles, summaries, and messages…", "搜索标题、摘要和消息…"),
        SCOPE_ALL => ("전체", "All", "全部"),
        SCOPE_PROJECT => ("프로젝트", "Project", "项目"),
        SCOPE_WORKSPACE => ("워크스페이스", "Workspace", "工作区"),
        AGENT_ALL => ("전체 에이전트", "All agents", "所有智能体"),
    }
    commands {
        QUICK => ("저장 명령", "Quick commands", "快捷命令"),
        EMPTY => ("저장한 명령이 없습니다", "No saved commands", "没有已保存的命令"),
        EDIT => ("편집…", "Edit…", "编辑…"),
        COPY => ("맥락 복사", "Copy context", "复制上下文"),
        COPY_HINT => ("최근 출력 {n}줄 복사", "Copy last {n} output lines", "复制最近 {n} 行输出"),
        SEARCH => ("저장 명령 검색…", "Search quick commands…", "搜索快捷命令..."),
        FAILED => ("맥락 복사 실패", "Failed to copy context", "复制上下文失败"),
    }
    popout {
        FLOAT_BUTTON => ("↗ 터미널", "↗ Terminal", "↗ 终端"),
        FLOAT_LABEL => (platform_text!("플로팅 터미널 (⌥⌘A)", "플로팅 터미널 (Ctrl+Alt+A)"), platform_text!("Floating terminal (⌥⌘A)", "Floating terminal (Ctrl+Alt+A)"), platform_text!("浮动终端（⌥⌘A）", "浮动终端（Ctrl+Alt+A）")),
        DASHBOARD => ("에이전트 대시보드", "Agent Dashboard", "智能体仪表盘"),
        DASHBOARD_LABEL => (platform_text!("에이전트 대시보드 (⇧⌘L)", "에이전트 대시보드 (Ctrl+Alt+Shift+L)"), platform_text!("Agent Dashboard (⇧⌘L)", "Agent Dashboard (Ctrl+Alt+Shift+L)"), platform_text!("智能体仪表板（⇧⌘L）", "智能体仪表板（Ctrl+Alt+Shift+L）")),
        FLOAT_MENU => ("플로팅 터미널", "Floating terminal", "浮动终端"),
        STATUS_OPEN_SETTINGS => ("설정 열기", "Open settings", "打开设置"),
        DAEMON_UP => ("데몬 연결됨", "Daemon connected", "守护进程已连接"),
        DAEMON_CONNECTING => ("데몬 재연결 중…", "Reconnecting to daemon…", "正在重新连接守护进程…"),
        DAEMON_FAILED => ("데몬 오류", "Daemon error", "守护进程错误"),
        EMPTY => ("세션 없음", "No sessions", "没有会话"),
        PREVIEW => ("메인 창에서 보이는 화면 미리보기", "Preview of screen visible in main window", "主窗口中当前可见画面的预览"),
        NO_PREVIEW => ("눌러서 세션으로 이동", "Click to go to session", "点击前往会话"),
        LANE_WORKING => ("작업 중", "Working", "工作中"),
        LANE_NEEDS_YOU => ("확인 필요", "Needs You", "需要你"),
        LANE_DONE => ("완료", "Done", "完成"),
        LANE_UNKNOWN => ("알 수 없음", "Unknown", "未知"),
        COUNTS => ("세션 {sessions} · 확인 필요 {needs_you}", "Sessions {sessions} · Needs You {needs_you}", "会话 {sessions} · 需要你处理 {needs_you}"),
        OPEN_ADMIN_ACCOUNTS => ("관리자 페이지 (계정 · SSH · 설정)…", "Admin & Settings (Accounts, SSH)…", "管理与设置（账户、SSH）…"),
        OPEN_SSH_SETTINGS => ("SSH 호스트 설정…", "SSH Host Settings…", "SSH 主机设置…"),
        SSH_MENU_BTN => ("SSH ({count})", "SSH ({count})", "SSH（{count}）"),
        SSH_MENU_TITLE => ("원격 SSH 호스트 연결 (PC-to-PC)", "Connect to SSH Host (PC-to-PC)", "连接到 SSH 主机（电脑到电脑）"),
        ORCH_MENU_BTN => ("오케스트레이션 ({runs}·{tasks})", "Orch ({runs}·{tasks})", "编排（{runs}·{tasks}）"),
        ORCH_MENU_TITLE => ("멀티 에이전트 오케스트레이션 · 핸드오프", "Multi-Agent Orchestration & Handoff", "多智能体编排与交接"),
        ORCH_GATE_APPROVE => ("승인: {id} ({summary})", "Approve: {id} ({summary})", "批准：{id}（{summary}）"),
        ORCH_GATE_REJECT => ("거절: {id} ({summary})", "Reject: {id} ({summary})", "拒绝：{id}（{summary}）"),
        ORCH_HANDOFF_CODEX => ("현재 세션 맥락 → Codex 핸드오프 복사", "Copy Session Handoff -> Codex", "复制会话交接内容 → Codex"),
        ORCH_HANDOFF_CLAUDE => ("현재 세션 맥락 → Claude 핸드오프 복사", "Copy Session Handoff -> Claude", "复制会话交接内容 → Claude"),
        PORTS_MENU_BTN => ("포트 ({count})", "Ports ({count})", "端口（{count}）"),
        PORTS_MENU_TITLE => ("감지된 로컬 서버 · URL 열기", "Detected Local Servers & URLs", "检测到的本地服务器与 URL"),
        PORTS_EMPTY => ("감지된 로컬 포트 없음", "No local ports detected", "未检测到本地端口"),
        PENDING_QUESTIONS => ("대기 중인 질문", "Pending Questions", "待回答的问题"),
        QUESTION_YES => ("예", "Yes", "是"),
        QUESTION_NO => ("아니오", "No", "否"),
        WORKERS => ("워커", "Workers", "工作者"),
        WORKER_RELEASE => ("[해제]", "[Release]", "[释放]"),
        HANDOFF_WAITING => ("핸드오프 → {agent} 준비 대기 중…", "Handoff → {agent} waiting for the agent…", "交接 → {agent}，正在等待智能体…"),
        HANDOFF_ERR_TIMEOUT => ("핸드오프 → {agent} 실패: 에이전트가 준비되지 않았습니다. 클립보드의 브리프를 직접 붙여넣으세요", "Handoff → {agent} failed: the agent did not become ready. Paste the brief from the clipboard manually", "交接 → {agent} 失败：智能体未就绪。请手动从剪贴板粘贴任务简报"),
        HANDOFF_ERR_EXITED => ("핸드오프 → {agent} 실패: 에이전트가 시작 중 종료됐습니다. 클립보드의 브리프를 직접 붙여넣으세요", "Handoff → {agent} failed: the agent exited during startup. Paste the brief from the clipboard manually", "交接 → {agent} 失败：智能体在启动期间退出。请手动从剪贴板粘贴任务简报"),
        HANDOFF_ERR_BLOCKED => ("핸드오프 → {agent} 실패: trust/권한 확인에 멈춰 있습니다. 먼저 답한 뒤 클립보드의 브리프를 붙여넣으세요", "Handoff → {agent} failed: it is blocked on a trust/permission prompt. Answer it first, then paste the brief from the clipboard", "交接 → {agent} 失败：被信任/权限提示阻塞。请先回答该提示，再从剪贴板粘贴任务简报"),
        HANDOFF_ERR_SEND => ("핸드오프 → {agent} 실패: {reason}. 클립보드의 브리프를 직접 붙여넣으세요", "Handoff → {agent} failed: {reason}. Paste the brief from the clipboard manually", "交接 → {agent} 失败：{reason}。请手动从剪贴板粘贴任务简报"),
        WORKER_RELEASE_FAILED => ("워커 해제 실패: {reason}", "Worker release failed: {reason}", "释放工作者失败：{reason}"),
        QUESTION_ANSWER_FAILED => ("질문 응답 실패: {reason}", "Failed to answer question: {reason}", "回答问题失败：{reason}"),
        GATE_RESOLVE_FAILED => ("승인 처리 실패: {reason}", "Failed to resolve gate: {reason}", "处理审批失败：{reason}"),
        ORCH_EMPTY => ("아직 Run이 없습니다 · `krill orchestration run-create`로 만들거나 에이전트에게 /krill-orchestration을 요청하세요", "No runs yet · Create one with `krill orchestration run-create` or ask an agent for /krill-orchestration", "暂无运行记录 · 使用 `krill orchestration run-create` 创建，或让智能体运行 /krill-orchestration"),
    }
    file_format {
        KIND_MEDIA => ("오디오·비디오 파일", "Audio or video file", "音频或视频文件"),
        KIND_FONT => ("글꼴 파일", "Font file", "字体文件"),
        KIND_PDF => ("PDF 문서", "PDF document", "PDF 文档"),
        KIND_HTML => ("HTML 웹 문서", "HTML web document", "HTML 网页文档"),
        KIND_BINARY => ("바이너리 파일", "Binary file", "二进制文件"),
        KIND_TOO_LARGE => ("미리보기 한도를 넘는 큰 파일", "File exceeds the preview limit", "文件超出预览上限"),
        NO_PREVIEW => ("앱 안에서 미리볼 수 없습니다", "This file can't be previewed in the app", "无法在应用中预览此文件"),
        HTML_PREVIEW_DESC => ("브라우저에서 렌더링된 화면을 확인하거나 코드 편집기로 소스를 수정할 수 있습니다.", "Open in your browser to view the rendered page, or switch to the code editor to edit the source.", "在浏览器中打开以查看渲染后的页面，或切换到代码编辑器编辑源代码。"),
        OPEN_DEFAULT => ("기본 앱으로 열기", "Open with Default App", "用默认应用打开"),
        OPEN_ON_THIS_PC => ("이 Mac에서 열기", "Open on This Mac", "在此 Mac 上打开"),
        REVEAL => ("Finder에서 보기", "Reveal in Finder", "在访达中显示"),
        DOWNLOAD_AND_REVEAL => ("내려받아 Finder에서 보기", "Download and Reveal in Finder", "下载并在访达中显示"),
        DOWNLOADING_PERCENT => ("내려받는 중 {percent}%", "Downloading {percent}%", "正在下载 {percent}%"),
        CANCEL_DOWNLOAD => ("취소", "Cancel", "取消"),
        STAGE_FAILED => ("원격 파일을 내려받지 못했습니다: {error}", "Couldn't download the remote file: {error}", "无法下载远程文件：{error}"),
        STAGE_NO_SPACE => ("디스크 여유 공간이 부족해 원격 파일을 내려받을 수 없습니다", "Not enough disk space to download the remote file", "磁盘空间不足，无法下载远程文件"),
        STAGE_TOO_LARGE => ("파일이 너무 커서 내려받을 수 없습니다(최대 {limit})", "File is too large to download (limit {limit})", "文件过大，无法下载（上限 {limit}）"),
        FIT => ("맞춤", "Fit", "适应窗口"),
        ACTUAL_SIZE => ("100%", "100%", "100%"),
        ZOOM_IN => ("확대", "Zoom In", "放大"),
        ZOOM_OUT => ("축소", "Zoom Out", "缩小"),
        IMAGE_INVALID => ("이미지 크기를 읽을 수 없습니다", "Couldn't read the image dimensions", "无法读取图片尺寸"),
        IMAGE_TOO_LARGE => ("{width}×{height} 이미지는 미리보기 한도를 넘습니다", "The {width}×{height} image exceeds the preview limit", "{width}×{height} 的图片超出预览上限"),
        CSV_TRUNCATED => ("앞부분 {rows}행만 표시합니다", "Showing only the first {rows} rows", "仅显示前 {rows} 行"),
        IPYNB_INVALID => ("노트북을 읽을 수 없습니다(nbformat 4 JSON만 지원)", "Couldn't read the notebook (only nbformat 4 JSON is supported)", "无法读取笔记本（仅支持 nbformat 4 JSON）"),
        IPYNB_EMPTY => ("셀이 없습니다", "No cells", "没有单元格"),
        IPYNB_OUTPUT_OMITTED => ("{mime} 출력 생략", "{mime} output omitted", "已省略 {mime} 输出"),
        MARKDOWN_INLINE_TRUNCATED => ("+{kib} KiB 더 있음 (전체 블록을 보려면 파일 미리보기에서 여세요)", "+{kib} KiB more (open full file preview to scroll all blocks)", "还有 +{kib} KiB（打开完整文件预览以滚动查看所有区块）"),
    }
    permissions {
        LOCATION_SKIP_SUMMARY => ("개발 실행에서는 설치 위치 점검을 건너뜁니다.", "Location check skipped for dev runs.", "开发运行时跳过安装位置检查。"),
        LOCATION_SKIP_DETAIL => ("비번들 실행(`cargo run` 등)에는 App Translocation이 적용되지 않습니다.", "App Translocation does not apply to unbundled runs (`cargo run`, etc.).", "App Translocation 不适用于未打包运行（`cargo run` 等）。"),
        LOCATION_TRANSLOCATED_SUMMARY => ("Krill.app이 격리 실행(App Translocation) 중입니다.", "Krill.app is running translocated (App Translocation).", "Krill.app 正通过 App Translocation 运行。"),
        LOCATION_TRANSLOCATED_DETAIL => ("현재 경로: {current}. Krill.app을 응용 프로그램 폴더로 옮긴 뒤 다시 여세요.", "Current path: {current}. Move Krill.app to the Applications folder and reopen it.", "当前路径：{current}。请将 Krill.app 移到“应用程序”文件夹并重新打开。"),
        LOCATION_DMG_SUMMARY => ("Krill.app이 디스크 이미지 마운트에서 실행 중입니다.", "Krill.app is running from a mounted disk image.", "Krill.app 正从已挂载的磁盘映像运行。"),
        LOCATION_DMG_DETAIL => ("현재 경로: {current}. Krill.app을 응용 프로그램 폴더로 옮긴 뒤 다시 여세요.", "Current path: {current}. Move Krill.app to the Applications folder and reopen it.", "当前路径：{current}。请将 Krill.app 移到“应用程序”文件夹并重新打开。"),
        LOCATION_OK_SUMMARY => ("설치 위치가 정상입니다.", "Install location looks good.", "安装位置正常。"),
        LOCATION_OK_DETAIL => ("실행 경로: {current}", "Executable path: {current}", "可执行文件路径：{current}"),
        NOTIFICATIONS_SKIP_SUMMARY => ("알림 권한을 조회할 수 없습니다.", "Couldn't read the notification permission.", "无法读取通知权限。"),
        NOTIFICATIONS_SKIP_DETAIL => ("비번들 실행이거나 조회 시간 초과입니다. 번들로 실행한 뒤 다시 검사하세요.", "Unbundled run or query timeout. Run the bundled app and check again.", "未打包运行或查询超时。请运行已打包的应用后再次检查。"),
        NOTIFICATIONS_OK_SUMMARY => ("알림이 허용되어 있습니다.", "Notifications are allowed.", "已允许通知。"),
        NOTIFICATIONS_OK_DETAIL => ("입력 대기·작업 완료 알림이 배너로 표시됩니다.", "Input-wait and completion alerts show as banners.", "等待输入和完成提醒会以横幅显示。"),
        NOTIFICATIONS_EPHEMERAL_SUMMARY => ("알림이 허용되어 있습니다(임시 세션).", "Notifications are allowed (ephemeral session).", "已允许通知（临时会话）。"),
        NOTIFICATIONS_EPHEMERAL_DETAIL => ("현재 세션 동안 알림이 표시됩니다.", "Notifications show for the current session.", "通知仅在当前会话中显示。"),
        NOTIFICATIONS_PROVISIONAL_SUMMARY => ("알림이 임시 허용(조용히 전달) 상태입니다.", "Notifications are provisionally allowed (delivered quietly).", "通知为临时允许（静默送达）。"),
        NOTIFICATIONS_PROVISIONAL_DETAIL => ("알림 센터에만 쌓이고 배너·소리가 나지 않을 수 있습니다. 배너 알림이 필요하면 설정에서 허용으로 바꾸세요.", "They may pile up in Notification Center without banners or sound. Switch to Allow in Settings for banner alerts.", "它们可能只会在通知中心累积，不显示横幅或播放声音。如需横幅提醒，请在设置中改为“允许”。"),
        NOTIFICATIONS_NOTDETERMINED_SUMMARY => ("알림 허용을 아직 묻지 않았습니다.", "Notification permission hasn't been asked for yet.", "尚未请求通知权限。"),
        NOTIFICATIONS_NOTDETERMINED_DETAIL => ("[알림 허용]을 누르면 시스템 허용 대화상자가 뜹니다.", "Pressing the allow button shows the system permission dialog.", "点击允许按钮后会显示系统权限对话框。"),
        NOTIFICATIONS_DENIED_SUMMARY => ("알림이 거부되어 있습니다.", "Notifications are denied.", "通知已被拒绝。"),
        NOTIFICATIONS_DENIED_DETAIL => ("입력 대기·작업 완료 알림이 조용히 사라집니다. 설정에서 Krill 알림을 켜세요.", "Input-wait and completion alerts silently disappear. Turn on Krill notifications in Settings.", "等待输入和完成提醒会静默消失。请在设置中开启 Krill 通知。"),
        QUARANTINE_SKIP_SUMMARY => ("개발 실행에서는 격리 속성 점검을 건너뜁니다.", "Quarantine check skipped for dev runs.", "开发运行时跳过隔离属性检查。"),
        QUARANTINE_SKIP_DETAIL => ("비번들 실행에는 번들 격리 속성이 없습니다.", "Unbundled runs have no bundle quarantine attribute.", "未打包运行没有包隔离属性。"),
        QUARANTINE_WARN_SUMMARY => ("번들에 격리 속성이 남아 있습니다.", "The bundle still has a quarantine attribute.", "应用包仍带有隔离属性。"),
        QUARANTINE_WARN_DETAIL => ("다운로드·디스크 이미지 경유 설치 흔적입니다. 응용 프로그램 폴더로 옮기고 한 번 실행하면 해소됩니다.", "A leftover from a download or disk-image install. Move it to the Applications folder and launch it once to clear.", "这是下载或磁盘映像安装留下的痕迹。请将其移到“应用程序”文件夹并启动一次以清除。"),
        QUARANTINE_OK_SUMMARY => ("번들에 격리 속성이 없습니다.", "The bundle has no quarantine attribute.", "应用包没有隔离属性。"),
        QUARANTINE_OK_DETAIL => ("Gatekeeper 재확인 대상이 아닙니다.", "Not subject to Gatekeeper re-checks.", "不会被 Gatekeeper 重新检查。"),
        FOLDERS_IDLE_SUMMARY => ("폴더 접근은 버튼을 눌러 검사합니다.", "Press the button to check folder access.", "点击按钮检查文件夹访问权限。"),
        FOLDERS_IDLE_DETAIL => ("문서·데스크톱·다운로드 읽기 프로브는 동의 대화상자를 띄울 수 있어 자동 실행하지 않습니다.", "Reading Documents, Desktop, and Downloads can show a consent dialog, so it never runs automatically.", "读取“文稿”“桌面”和“下载”文件夹时可能弹出授权对话框，因此不会自动执行检查。"),
        FOLDERS_OK_SUMMARY => ("문서·데스크톱·다운로드 폴더를 읽을 수 있습니다.", "Documents, Desktop, and Downloads are readable.", "可以读取“文稿”“桌面”和“下载”文件夹。"),
        FOLDERS_OK_DETAIL => ("세션 셸의 작업 폴더 접근이 막히지 않습니다.", "Session shells can reach working folders.", "会话中的 Shell 可以访问工作文件夹。"),
        FOLDERS_FAIL_SUMMARY => ("폴더 접근이 막혀 있습니다({denied}).", "Folder access is blocked ({denied}).", "文件夹访问被阻止（{denied}）。"),
        FOLDERS_FAIL_DETAIL => ("에이전트 세션이 이 폴더의 파일을 읽지 못합니다. 설정에서 Krill의 파일 및 폴더 접근을 허용하세요.", "Agent sessions can't read files here. Allow file and folder access for Krill in Settings.", "智能体会话无法读取这里的文件。请在设置中允许 Krill 访问文件和文件夹。"),
        FULLDISK_OK_SUMMARY => ("전체 디스크 접근이 허용되어 있습니다.", "Full disk access is allowed.", "已允许完全磁盘访问权限。"),
        FULLDISK_OK_DETAIL => ("에이전트가 보호 경로(`~/Library` 등)를 읽을 수 있습니다.", "Agents can read protected locations (`~/Library`, etc.).", "智能体可以读取受保护的位置（`~/Library` 等）。"),
        FULLDISK_WARN_SUMMARY => ("전체 디스크 접근이 없습니다.", "No full disk access.", "没有完全磁盘访问权限。"),
        FULLDISK_WARN_DETAIL => ("에이전트가 보호 경로(`~/Library` 등)를 볼 때만 필요합니다. 평소에는 허용하지 않아도 됩니다.", "Only needed when agents must see protected locations (`~/Library`, etc.). Leave it off otherwise.", "仅在智能体需要查看受保护位置（`~/Library` 等）时才需要开启。否则请保持关闭。"),
        FOLDER_DOCUMENTS => ("문서", "Documents", "文稿"),
        FOLDER_DESKTOP => ("데스크톱", "Desktop", "桌面"),
        FOLDER_DOWNLOADS => ("다운로드", "Downloads", "下载"),
    }
    // krilld가 영어로 보내는 알림. 앱이 `cached_notice`로 언어에 맞춘다. 한글은 예전 버전이 남긴 값도 맞춘다.
    session_switch {
        TITLE => ("{next} 계정으로 전환됨", "Switched to {next}", "已切换到 {next}"),
        DETAIL => ("실행 중인 세션을 재시작해 {next} 계정으로 이어갑니다. 작업 중인 세션은 현재 작업을 멈추고 재시작됩니다.", "Restart running sessions to continue on {next}. Working sessions stop their current task and restart.", "重启正在运行的会话，以便继续使用 {next}。工作中的会话会停止当前任务并重启。"),
        REVIEW_DETAIL => ("일부 세션이 {next}로 이동되지 않았습니다.", "Some sessions didn't move to {next}.", "部分会话未能迁移到 {next}。"),
        GROUP_PREVIOUS => ("이전 계정({prev})에서 실행 중 ({count})", "Running on previous account ({prev}) ({count})", "正在使用上一账户（{prev}）运行（{count}）"),
        GROUP_ELSEWHERE => ("다른 계정에서 실행 중 ({count})", "Running on other accounts ({count})", "正在使用其他账户运行（{count}）"),
        GROUP_CANT_MOVE => ("이동 불가 ({count})", "Can't move ({count})", "无法移动（{count}）"),
        NO_SESSION => ("재개 불가", "Can't resume", "无法恢复"),
        UNKNOWN_ACCOUNT => ("계정 미상", "Account unknown", "账户未知"),
        OWN_FOLDER => ("개인 폴더 사용", "Uses your own folder", "使用你自己的文件夹"),
        SHARED_SESSION => ("다른 패인에 열림", "Also open in another pane", "在另一个窗格中也已打开"),
        PENDING_HANDOFF => ("전환 진행 중", "Switch in progress", "切换进行中"),
        BUSY => ("작업 중", "Working", "工作中"),
        IDLE => ("대기 중", "Idle", "空闲"),
        DONT_ASK => ("다시 묻지 않기 (자동 재시작)", "Don't ask again (restart automatically)", "不再询问（自动重启）"),
        KEEP => ("그대로 유지", "Keep as is", "保持不变"),
        RESTART => ("{count}개 세션 재시작", "Restart {count} sessions", "重启 {count} 个会话"),
        POLICY_TITLE => ("실행 중 세션 처리", "Running sessions on switch", "切换时的运行中会话"),
        POLICY_ASK => ("매번 묻기", "Ask every time", "每次都问"),
        POLICY_RESTART => ("자동 재시작", "Restart automatically", "自动重启"),
        POLICY_KEEP => ("기존 세션 유지", "Keep existing sessions", "保留现有会话"),
    }
    daemon_notice {
        MOBILE_MODE_CHANGED => ("모바일 연결 모드가 변경되었습니다", "Mobile connection mode changed", "移动端连接模式已更改"),
        PAIRING_CANCELLED => ("페어링 요청이 취소되었거나 만료되었습니다", "The pairing request was cancelled or expired", "配对请求已取消或已过期"),
        TAILSCALE_BACKUP => ("Tailscale 백업 주소를 열 수 없습니다. Tailscale 연결을 확인하세요", "Can't open the Tailscale backup address. Check your Tailscale connection", "无法打开 Tailscale 备用地址。请检查 Tailscale 连接"),
        MOBILE_WEB_NOT_DEPLOYED => ("이 버전의 모바일 웹앱이 아직 배포되지 않아 새 기기를 연결할 수 없습니다", "This version's mobile web app isn't deployed yet, so new devices can't connect", "此版本的移动端 Web 应用尚未部署，因此新设备无法连接"),
        RELAY_FAILED => ("모바일 릴레이에 연결하지 못했습니다. 네트워크를 확인한 뒤 다시 시도하세요", "Couldn't connect to the mobile relay. Check your network and try again", "无法连接移动端中继。请检查网络后重试"),
        USAGE_CREDENTIALS => ("저장된 계정 로그인 정보를 읽지 못했습니다", "Couldn't read saved sign-in credentials for this account", "无法读取此账户保存的登录凭据"),
        USAGE_EXPIRED => ("계정 로그인이 만료되었습니다. 해당 CLI에서 갱신하거나 다시 로그인하세요", "Account sign-in expired. Refresh it in that account's CLI or sign in again", "账户登录已过期。请在该账户的 CLI 中刷新，或重新登录"),
        USAGE_REQUEST => ("지금은 사용량을 확인할 수 없습니다", "Couldn't check usage right now", "目前无法检查用量"),
        USAGE_TRANSPORT => ("사용량 서버에 연결하지 못했습니다. 네트워크를 확인하세요", "Couldn't reach the usage service. Check your network", "无法连接用量服务。请检查网络"),
        USAGE_HTTP_401 => ("사용량을 확인하려면 이 계정에 다시 로그인하세요", "Sign in to this account again to check usage", "请重新登录此账户以检查用量"),
        USAGE_HTTP_403 => ("이 계정의 사용량을 확인할 수 없습니다", "Couldn't check usage for this account", "无法检查此账户的用量"),
        USAGE_UNSUPPORTED => ("이 계정은 사용량 조회를 지원하지 않습니다", "Usage details aren't available for this account", "此账户无法提供用量详情"),
        USAGE_RESPONSE => ("사용량 응답을 확인하지 못했습니다. 잠시 후 다시 시도하세요", "Couldn't read usage details right now. Try again later", "目前无法读取用量详情。请稍后重试"),
        USAGE_INTERNAL => ("지금은 사용량을 확인할 수 없습니다. 잠시 후 다시 시도하세요", "Couldn't check usage right now. Try again later", "目前无法检查用量。请稍后重试"),
        USAGE_RATE_LIMITED => ("사용량 조회 요청이 잠시 제한되었습니다", "Usage check is temporarily rate-limited", "用量检查暂时受到速率限制"),
        USAGE_REFRESH_FAILED => ("사용량 새로고침에 실패했습니다", "Usage refresh failed", "用量刷新失败"),
        USAGE_LAST_VALUE => ("마지막 확인 값", "last known value", "上次已知值"),
        VOICE_PIPITO_NOT_RUNNING => ("Pipito가 실행 중이 아닙니다. Pipito를 연 뒤 다시 시도하세요", "Pipito is not running. Open Pipito and try again", "Pipito 未运行。请打开 Pipito 后重试"),
        VOICE_PIPITO_NOT_INSTALLED => ("Pipito가 설치되어 있지 않습니다", "Pipito is not installed", "未安装 Pipito"),
        VOICE_PIPITO_INVALID_RESPONSE => ("Pipito 응답을 읽지 못했습니다", "Could not read the Pipito response", "无法读取 Pipito 的响应"),
        VOICE_TRANSCRIBE_FAILED => ("음성 받아쓰기에 실패했습니다. 잠시 후 다시 시도하세요", "Voice transcription failed. Try again in a moment", "语音转写失败。请稍后重试"),
        VOICE_LEARN_FAILED => ("단어 학습에 실패했습니다. 잠시 후 다시 시도하세요", "Could not save vocabulary learning. Try again in a moment", "无法保存词汇学习结果。请稍后重试"),
        VOICE_EMPTY_AUDIO => ("마이크에서 녹음된 음성이 없습니다", "No audio captured from the microphone", "未从麦克风捕获到音频"),
        VOICE_TOO_LONG => ("녹음이 너무 깁니다. 더 짧게 나눠 말해 주세요", "Recording is too long. Try a shorter clip", "录音过长。请使用更短的片段"),
        VOICE_DAEMON_OUTDATED => ("데몬이 음성 기능을 지원하지 않습니다. 데몬을 재시작해 업데이트하세요", "The daemon does not support voice dictation. Restart the daemon to update", "守护进程不支持语音听写。请重启守护进程以更新"),
        VOICE_MIC_START_FAILED => (
            platform_text!(
                "마이크를 시작하지 못했습니다. macOS 마이크 권한을 확인하세요",
                "마이크를 시작하지 못했습니다. OS 마이크 권한을 확인하세요"
            ),
            platform_text!(
                "Could not start the microphone. Check macOS Microphone permission",
                "Could not start the microphone. Check OS microphone permission"
            ),
            platform_text!("无法启动麦克风。请检查 macOS 麦克风权限", "无法启动麦克风。请检查操作系统麦克风权限"),
        ),
        VOICE_MIC_UNAVAILABLE => ("마이크를 사용할 수 없습니다. 오디오 입력 장치와 권한을 확인하세요", "Microphone is unavailable. Check your audio input device and permissions", "麦克风不可用。请检查音频输入设备和权限"),
        VOICE_UNEXPECTED_REPLY => ("음성 서비스에서 예상하지 못한 응답이 왔습니다. 다시 시도하세요", "Unexpected response from the voice service. Please try again", "语音服务返回了意外响应。请重试"),
        TAILSCALE_NOT_CONNECTED => ("Tailscale이 연결되어 있지 않습니다", "Tailscale is not connected", "Tailscale 未连接"),
        TAILSCALE_SERVE_STOPPED => ("Tailscale Serve가 중지되었습니다", "Tailscale Serve stopped", "Tailscale Serve 已停止"),
        TAILSCALE_HTTPS_FAILED => ("Tailscale HTTPS 설정에 실패했습니다. Tailscale 설정을 확인하세요", "Tailscale HTTPS setup failed. Check your Tailscale configuration", "Tailscale HTTPS 设置失败。请检查 Tailscale 配置"),
        RELAY_INVALID_RESPONSE => ("릴레이 서버 응답을 읽지 못했습니다", "Could not read the relay server response", "无法读取中继服务器响应"),
        RELAY_REQUEST_FAILED => ("릴레이 요청에 실패했습니다. 잠시 후 다시 시도하세요", "Relay request failed. Try again in a moment", "中继请求失败。请稍后重试"),
        MOBILE_WORKER_UNAVAILABLE => ("모바일 연결 서비스를 사용할 수 없습니다. 잠시 후 다시 시도하세요", "Mobile service is unavailable. Try again in a moment", "移动端服务不可用。请稍后重试"),
        PASTE_REFUSED_NO_BRACKETED => ("붙여넣기가 거부되었습니다: 이 프로그램은 bracketed paste를 사용하지 않습니다", "Paste refused: the program does not use bracketed paste", "拒绝粘贴：程序未启用括号粘贴模式"),
        COMPOSER_MODEL_WIN_UNAVAILABLE => ("Windows에서는 검증된 모델 전환을 지원하지 않습니다. 현재 모델로 계속 대화하세요.", "Verified model changes are unavailable on Windows. Keep chatting with the current model.", "Windows 上无法使用已验证的模型切换，请继续使用当前模型对话"),
        BOTS_DAEMON_OUTDATED => ("데몬이 봇 기능을 지원하지 않습니다. 데몬을 재시작해 업데이트하세요", "The daemon does not support bots. Restart the daemon to update", "守护进程不支持机器人。请重启守护进程以更新"),
        BOTS_UNEXPECTED_REPLY => ("데몬에서 예상하지 못한 응답이 왔습니다. 다시 시도하세요", "Unexpected response from the daemon. Please try again", "守护进程返回了意外响应。请重试"),
        OAUTH_CANCELLED => ("로그인을 취소했습니다", "Sign-in was cancelled", "登录已取消"),
        OAUTH_TIMED_OUT => ("로그인 응답 시간이 초과되었습니다. 다시 시도하세요", "Sign-in timed out. Please try again", "登录超时。请重试"),
        GOOGLE_TOKEN_EXPIRED => ("Google 인증이 만료되었습니다. 다시 로그인하세요", "Google sign-in expired. Please sign in again", "Google 登录已过期。请重新登录"),
        MCP_PKCE_UNSUPPORTED => ("MCP OAuth 서버가 필수 보안 방식(PKCE S256)을 지원하지 않습니다", "The MCP OAuth server does not support required PKCE S256", "MCP OAuth 服务器不支持必需的 PKCE S256"),
        GITHUB_TOKEN_MISSING => ("GitHub 토큰이 설정되어 있지 않고 gh CLI 대체도 꺼져 있습니다", "GitHub token is not set and gh CLI fallback is disabled", "未设置 GitHub 令牌，且 gh CLI 后备方案已禁用"),
        GH_TIMED_OUT => ("GitHub CLI(gh) 응답 시간이 초과되었습니다", "GitHub CLI (gh) timed out", "GitHub CLI（gh）已超时"),
        GH_FAILED => ("GitHub CLI(gh) 실행에 실패했습니다. gh auth status를 확인하세요", "GitHub CLI (gh) failed. Check gh auth status", "GitHub CLI（gh）执行失败。请检查 gh auth status"),
        GITHUB_RATE_LIMITED => ("GitHub API 요청 한도에 도달했습니다. 잠시 후 다시 시도하세요", "GitHub API rate limit reached. Try again later", "已达到 GitHub API 速率限制。请稍后重试"),
        LINEAR_KEY_MISSING => ("Linear API 키가 설정되어 있지 않습니다", "Linear API key is not configured", "未配置 Linear API 密钥"),
        LINEAR_AUTH_REJECTED => ("Linear 인증이 거부되었습니다. API 키를 확인하세요", "Linear authentication was rejected. Check your API key", "Linear 身份验证被拒绝。请检查 API 密钥"),
        COMPOSIO_KEY_MISSING => ("Composio API 키가 설정되어 있지 않습니다", "Composio API key is not configured", "未配置 Composio API 密钥"),
        COMPOSIO_KEY_REJECTED => ("Composio API 키가 거부되었습니다. 키를 확인하세요", "Composio API key was rejected. Check your key", "Composio API 密钥被拒绝。请检查密钥"),
        CREDENTIALS_REJECTED => ("서비스 인증이 거부되었습니다. 로그인이나 API 키를 확인하세요", "Service rejected credentials. Check your sign-in or API key", "服务拒绝了凭据。请检查登录信息或 API 密钥"),
        SERVICE_RATE_LIMITED => ("서비스 요청 한도에 도달했습니다. 잠시 후 다시 시도하세요", "Service rate limit reached. Try again later", "已达到服务速率限制。请稍后重试"),
        BOT_NOT_FOUND => ("봇을 찾을 수 없습니다", "Bot not found", "找不到机器人"),
        TASK_BOT_PAUSED => ("봇이 일시정지되어 작업을 옮길 수 없습니다", "The bot is paused, so its work can't be moved", "机器人已暂停，无法移动其工作"),
        TASK_CLOSED => ("이미 끝난 작업입니다", "This work is already closed", "此工作已经结束"),
        TASK_HELD_BY_WORKER => ("워커가 맡은 작업은 옮길 수 없습니다", "A worker is on this, so it can't be moved", "有工作者正在处理，无法移动"),
        TASK_NOT_PARALLEL => ("별도로 진행 중인 작업이 아닙니다", "This isn't running as its own work", "此工作并非单独进行中"),
        TASK_ALREADY_PARALLEL => ("이미 별도 작업으로 진행 중입니다", "This already runs as its own work", "此工作已经作为单独工作进行中"),
        BOT_NOT_SET_UP => ("봇 설정이 아직 완료되지 않았습니다", "Bot is not set up yet", "机器人尚未设置完成"),
        BOT_HISTORY_UNREADABLE => ("이전 대화 기록을 읽지 못해 이어지지 않았습니다", "Earlier conversation could not be read and was not carried over", "无法读取之前的对话，因此未能沿用"),
        BOT_ALREADY_RUNNING => ("이미 실행 중입니다", "Already running", "已在运行"),
        GROUP_NO_ACTIVE_BOTS => ("그룹에 활성 상태인 봇이 없습니다", "This group has no active member bots", "此群组中没有活跃的成员机器人"),
    }
    // CLI·모바일·다른 호스트에서 바뀐 기본 계정 안내.
    // Orca's "Import from another app" (`bots.import`).
    import_bot {
        TITLE => ("다른 앱에서 가져오기", "Import from another app", "从其他应用导入"),
        DESCRIPTION => ("새 봇이 옛 봇을 읽고 스스로 설정합니다.", "Your new bot reads the old one and sets itself up.", "新机器人会读取旧机器人，并自行完成设置。"),
        EXPORT_DESCRIPTION => ("옛 봇에게 자신의 사본을 만들어 달라고 한 뒤, 그 사본을 새 봇에게 주세요.", "Ask your old bot for a copy of itself, then give the copy to your new bot.", "让旧机器人生成一份自己的副本，再把副本交给新机器人。"),
        NAME_PLACEHOLDER => ("봇 이름", "Name your bot", "为你的机器人命名"),
        SUGGESTION => ("{name}(으)로 이름 짓기", "Name it {name}", "将其命名为 {name}"),
        OLD_BOT => ("옛 봇", "Old bot", "旧机器人"),
        NEW_BOT_LABEL => ("새 봇", "New bot", "新机器人"),
        BRING_OVER => ("가져올 봇", "Bring over", "迁移过来"),
        LOOKING => ("이 컴퓨터에서 찾는 중…", "Looking on this computer…", "正在此电脑上查找…"),
        FOUND => ("{n}개 찾음", "{n} found", "找到 {n} 个"),
        FILTER => ("이름으로 찾기", "Filter by name", "按名称筛选"),
        ROW_DETAIL => ("{app} {kind}", "{app} {kind}", "{app} {kind}"),
        AGENT => ("에이전트", "agent", "智能体"),
        PROFILE => ("프로필", "profile", "配置文件"),
        DEFAULT_PROFILE => ("기본 프로필", "default profile", "默认配置文件"),
        OTHER_APP => ("다른 앱…", "Another app…", "其他应用…"),
        OTHER_APP_NOTE => ("옛 봇이 자기 파일을 복사해 줍니다", "Your old bot copies its files for you", "旧机器人会为你复制其文件"),
        SEND_STEP => ("옛 봇에게 이 메시지를 보내세요", "Send your old bot this message", "把这条消息发给旧机器人"),
        COPY_MESSAGE => ("메시지 복사", "Copy message", "复制消息"),
        COPIED => ("복사함", "Copied", "已复制"),
        SEE_MESSAGE => ("메시지 보기", "See the message", "查看消息"),
        ADD_STEP => ("옛 봇이 만든 폴더 추가", "Add the folder it made", "添加它生成的文件夹"),
        DROP_HINT => ("여기에 놓거나", "Drop it here, or", "拖放到这里，或"),
        CHOOSE_FOLDER => ("폴더 고르기…", "choose a folder…", "选择文件夹…"),
        REMOVE_PATH => ("{name} 빼기", "Remove {name}", "移除 {name}"),
        REPLY_PLACEHOLDER => ("옛 봇이 답을 썼다면 붙여 넣으세요", "Paste its reply, if it wrote one", "如果它写了回复，请粘贴在这里"),
        NONE_FOUND => ("OpenClaw(~/.openclaw), Hermes(~/.hermes), OpenBot에서 봇을 찾지 못했습니다.", "No bots found in OpenClaw (~/.openclaw), Hermes (~/.hermes) or OpenBot.", "在 OpenClaw（~/.openclaw）、Hermes（~/.hermes）或 OpenBot 中未找到机器人。"),
        EXPORT_NOT_ON_SERVER => ("이 컴퓨터의 내보내기 폴더는 아직 원격 컴퓨터로 보낼 수 없습니다. 폴더를 그 컴퓨터로 복사하거나 여기에서 봇을 만드세요.", "Export folders on this computer can’t go to another computer yet. Copy the folder there, or create the bot here.", "此电脑上的导出文件夹目前无法发送到另一台电脑。请将文件夹复制过去，或在此处创建机器人。"),
        ADD_FOLDER => ("폴더를 추가하세요", "Add its folder", "添加其文件夹"),
        NAME_IT => ("봇 이름을 정하세요", "Name your bot", "为你的机器人命名"),
        KEYS_STAY => ("키와 로그인은 옮겨지지 않습니다", "Keys and logins stay behind", "密钥和登录信息会留在原处"),
        NEVER_COPIED => ("키, 토큰, 로그인은 복사하지 않습니다. 여기에서 다시 연결하세요.", "Keys, tokens and logins are never copied; you reconnect them here.", "密钥、令牌和登录信息绝不会被复制；你需要在此处重新连接。"),
        BACK => ("뒤로", "Back", "返回"),
        CANCEL => ("취소", "Cancel", "取消"),
        CREATE => ("만들기", "Create", "创建"),
        CREATE_NAMED => ("{name} 만들기", "Create {name}", "创建 {name}"),
        CREATING => ("만드는 중…", "Creating…", "创建中…"),
        NOTHING_IMPORTED => ("가져온 봇이 없습니다.", "Nothing was imported.", "未导入任何内容。"),
        NUDGE_ONE => ("{app}에서 봇 1개를 찾았습니다.", "We found a bot in {app}.", "在 {app} 中发现了一个机器人。"),
        NUDGE_MANY => ("{app}에서 봇 {count}개를 찾았습니다.", "We found {count} bots in {app}.", "在 {app} 中发现了 {count} 个机器人。"),
        NUDGE_ACTION_ONE => ("가져오기", "Bring it over", "迁移过来"),
        NUDGE_ACTION_MANY => ("하나 가져오기", "Bring one over", "迁移一个过来"),
        NUDGE_DISMISS => ("다시 보지 않기", "Don't show again", "不再显示"),
        USE_SUGGESTION => ("“{name}” 쓰기", "Use “{name}”", "使用“{name}”"),
        TAB_KEY => ("Tab", "Tab", "Tab"),
        IMPORTED_AS => ("이전에 {bot}(으)로 가져옴", "imported before as {bot}", "之前已导入为 {bot}"),
        IMPORTED_BEFORE => ("{bot}을(를) 이 봇에서 가져왔습니다", "{bot} came from this bot", "{bot} 源自此机器人"),
        NAME_ANOTHER => ("새 복사본 봇 이름", "Name a new bot", "为新机器人命名"),
        UPDATE_BOT => ("{bot} 업데이트", "Update {bot}", "更新 {bot}"),
        UPDATE_DRAFT => ("{app}의 {name}에서 새로 바뀐 내용을 가져와 반영해 줘.", "Bring over anything new from {name} in {app}.", "把 {name} 在 {app} 中的新内容都迁移过来。"),
        CHANGE_PICTURE => ("사진 바꾸기", "Change picture", "更换头像"),
        CLOSE => ("닫기", "Close", "关闭"),
        REPLY_LABEL => ("옛 봇의 답변", "Its reply", "它的回复"),
        NO_FILE_SELECTED => ("추가할 수 있는 폴더나 파일이 없습니다.", "No readable folders or files found.", "未找到可读取的文件夹或文件。"),
        NO_MATCH => ("일치하는 봇이 없습니다", "No matching bots", "没有匹配的机器人"),
    }
    bot_misc_ux {
        IMPORT_ADD_MORE => ("+ 폴더나 파일 추가", "+ Choose folder / files", "+ 选择文件夹 / 文件"),
        DEFAULT_TRACKER_UNSET => ("기본 트래커 봇 지정 해제", "Unset default tracker bot", "取消默认跟踪机器人设置"),
        TPL_BACK => ("뒤로", "Back", "返回"),
        AVATAR_GEN_CANCEL_EDIT => ("취소", "Cancel", "取消"),
    }
    external_switch {
        SWITCHED => ("외부에서 {provider} 계정이 {account}(으)로 전환되었습니다", "{provider} switched to {account} outside this window", "{provider} 已在此窗口外切换到 {account}"),
        SWITCHED_KEEP => ("외부에서 {provider} 계정이 {account}(으)로 전환되었습니다 (실행 중 세션 유지)", "{provider} switched to {account} outside this window (running sessions kept)", "{provider} 已在此窗口外切换到 {account}（保留运行中的会话）"),
        SWITCHED_MOVED => ("외부에서 {provider} 계정이 {account}(으)로 전환되어 세션 {n}개를 옮겼습니다", "{provider} switched to {account} outside this window; moved {n} sessions", "{provider} 已在此窗口外切换到 {account}；已迁移 {n} 个会话"),
        SWITCHED_CANT_MOVE => ("{account}(으)로 전환됨, {n}개 세션을 옮기지 못했습니다", "Switched to {account}; {n} sessions couldn't be moved", "已切换到 {account}；有 {n} 个会话无法迁移"),
        SUMMARY => ("전환 가능 {movable}개, 이동 불가 {cant}개", "{movable} can switch, {cant} can't move", "{movable} 个可切换，{cant} 个无法迁移"),
        SWITCH_SESSIONS => ("세션 전환", "Switch sessions", "切换会话"),
        REVIEW_UNMOVED => ("미이동 확인", "Review unmoved", "查看未迁移项"),
        KEEP => ("유지", "Keep", "保留"),
        OK => ("확인", "OK", "确定"),
    }
    // A bot's Home in the right sidebar (Orca `bots.panel`, `bots.automations`, `bots.upNext`, `bots.items`).
    bot_home {
        TODAY_AT => ("오늘 {time}", "Today at {time}", "今天 {time}"),
        TOMORROW_AT => ("내일 {time}", "Tomorrow at {time}", "明天 {time}"),
        TOMORROW_LOWER => ("내일 {time}", "tomorrow {time}", "明天 {time}"),
        AM => ("오전", "AM", "上午"),
        PM => ("오후", "PM", "下午"),
        CLOCK_FULL => ("{ampm} {hour}:{minute}", "{hour}:{minute} {ampm}", "{ampm} {hour}:{minute}"),
        CLOCK_HOUR => ("{ampm} {hour}시", "{hour} {ampm}", "{ampm} {hour}点"),
        MONTH_DAY => ("{month} {day}일", "{month} {day}", "{month}{day}日"),
        DATE_TIME => ("{date} {time}", "{date}, {time}", "{date} {time}"),
        MONTH_YEAR => ("{year}년 {month}", "{month} {year}", "{year}年{month}"),
        WEEKDAY_SUN => ("일", "Sun", "周日"),
        WEEKDAY_MON => ("월", "Mon", "周一"),
        WEEKDAY_TUE => ("화", "Tue", "周二"),
        WEEKDAY_WED => ("수", "Wed", "周三"),
        WEEKDAY_THU => ("목", "Thu", "周四"),
        WEEKDAY_FRI => ("금", "Fri", "周五"),
        WEEKDAY_SAT => ("토", "Sat", "周六"),
        CAL_SUN => ("일", "S", "日"),
        CAL_MON => ("월", "M", "一"),
        CAL_TUE => ("화", "T", "二"),
        CAL_WED => ("수", "W", "三"),
        CAL_THU => ("목", "T", "四"),
        CAL_FRI => ("금", "F", "五"),
        CAL_SAT => ("토", "S", "六"),
        MONTH_SHORT_01 => ("1월", "Jan", "1月"),
        MONTH_SHORT_02 => ("2월", "Feb", "2月"),
        MONTH_SHORT_03 => ("3월", "Mar", "3月"),
        MONTH_SHORT_04 => ("4월", "Apr", "4月"),
        MONTH_SHORT_05 => ("5월", "May", "5月"),
        MONTH_SHORT_06 => ("6월", "Jun", "6月"),
        MONTH_SHORT_07 => ("7월", "Jul", "7月"),
        MONTH_SHORT_08 => ("8월", "Aug", "8月"),
        MONTH_SHORT_09 => ("9월", "Sep", "9月"),
        MONTH_SHORT_10 => ("10월", "Oct", "10月"),
        MONTH_SHORT_11 => ("11월", "Nov", "11月"),
        MONTH_SHORT_12 => ("12월", "Dec", "12月"),
        MONTH_FULL_01 => ("1월", "January", "1月"),
        MONTH_FULL_02 => ("2월", "February", "2月"),
        MONTH_FULL_03 => ("3월", "March", "3月"),
        MONTH_FULL_04 => ("4월", "April", "4月"),
        MONTH_FULL_05 => ("5월", "May", "5月"),
        MONTH_FULL_06 => ("6월", "June", "6月"),
        MONTH_FULL_07 => ("7월", "July", "7月"),
        MONTH_FULL_08 => ("8월", "August", "8月"),
        MONTH_FULL_09 => ("9월", "September", "9月"),
        MONTH_FULL_10 => ("10월", "October", "10月"),
        MONTH_FULL_11 => ("11월", "November", "11月"),
        MONTH_FULL_12 => ("12월", "December", "12月"),
        RAN_AT => ("{time}에 실행함", "Ran {time}", "上次运行：{time}"),
        RAN_YESTERDAY => ("어제 실행함", "Ran yesterday", "上次运行：昨天"),
        LOOKED => ("{time}에 둘러봄", "Looked {time}", "巡视于 {time}"),
        LOOKED_YESTERDAY => ("어제 {time}에 둘러봄", "Looked yesterday {time}", "巡视于昨天 {time}"),
        RUNNING_NAMED => ("{name} 실행 중", "Running {name}", "正在运行 {name}"),
        IDLE_NEXT => ("대기 중 · 다음 {when} · {name}", "Idle · next {when} · {name}", "空闲 · 下次 {when} · {name}"),
        NEXT_AT => ("다음 {when}", "Next {when}", "下次 {when}"),
        EVERY_MINUTE => ("1분마다", "every minute", "每分钟"),
        EVERY_MINUTES => ("{n}분마다", "every {n} minutes", "每 {n} 分钟"),
        EVERY_HOUR => ("1시간마다", "every hour", "每小时"),
        EVERY_HOURS => ("{n}시간마다", "every {n} hours", "每 {n} 小时"),
        EVERY_DAY => ("매일", "every day", "每天"),
        EVERY_DAYS => ("{n}일마다", "every {n} days", "每 {n} 天"),
        RUNS_EVERY => ("{every} 실행", "Runs {every}", "运行频率：{every}"),
        NEXT => ("다음", "Next", "下一步"),
        DUE_NOW => ("곧 실행", "Due now", "现已到期"),
        FAILED => ("실패", "Failed", "失败"),
        RUNNING => ("실행 중", "Running", "运行中"),
        PAUSED => ("일시정지됨", "Paused", "已暂停"),
        PAUSE_SHORT => ("일시정지", "Pause", "暂停"),
        RESUME_SHORT => ("재개", "Resume", "恢复"),
        RUN_NOW => ("지금 실행", "Run now", "立即运行"),
        RUN_QUEUED => ("자동화 실행을 시작했습니다.", "Automation run queued.", "自动化运行排队"),
        OPEN_IN_SETTINGS => ("봇 설정에서 열기", "Open in Bot settings", "在机器人设置中打开"),
        NEW_AUTOMATION => ("새 자동화", "New automation", "新建自动化"),
        NEW_AUTOMATION_DRAFT => ("다음 일을 하는 자동화를 만들어 줘: ", "Set up an automation that ", "设置一个自动化，让它"),
        ALL_AUTOMATIONS => ("자동화 {n}개 모두", "All {n} automations", "全部 {n} 个自动化"),
        PAUSED_COUNT => ("{n}개 일시정지됨", "{n} paused", "{n} 个已暂停"),
        TIDY_SETTINGS => ("메모리 정리 설정", "Tidy memory settings", "整理记忆设置"),
        LOOK_SETTINGS => ("둘러보기 설정", "Look around settings", "巡视设置"),
        LOOK_NOW => ("지금 둘러보기", "Look now", "立即巡视"),
        LOOKING_SHORT => ("둘러보는 중", "Looking around", "正在巡视"),
        NEW_COUNT => ("새 항목 {n}개", "{n} new", "新增 {n} 个"),
        START => ("시작", "Start", "开始"),
        DISMISS => ("무시", "Dismiss", "关闭"),
        MORE => ("더 보기", "More", "更多"),
        SNOOZE_WEEK => ("1주 뒤", "In a week", "一周后"),
        SNOOZE_UNTIL => ("다시 알릴 때", "Snooze until", "暂缓至"),
        SNOOZE_PICK => ("시간 고르기…", "Pick a time…", "选择时间…"),
        SNOOZE_CUSTOM => ("직접 정하기", "Custom time", "自定义时间"),
        SNOOZE_TIME => ("시간", "Time", "时间"),
        PREV_MONTH => ("이전 달", "Previous month", "上个月"),
        NEXT_MONTH => ("다음 달", "Next month", "下个月"),
        BACK => ("뒤로", "Back", "返回"),
        CLOSE => ("닫기", "Close", "关闭"),
        CANCEL_ALL => ("모두 취소", "Cancel all", "全部取消"),
        SELECT_ROW => ("{title} 선택", "Select {title}", "选择“{title}”"),
        MOVE_TO => ("옮기기", "Move to", "移至"),
        MOVE_ONE => ("항목 1개를 옮길 곳", "Move 1 item to", "将 1 个事项移至"),
        MOVE_MANY => ("항목 {n}개를 옮길 곳", "Move {n} items to", "将 {n} 个事项移至"),
        SELECTED_COUNT => ("{n}개 선택됨", "{n} selected", "已选择 {n} 个"),
        CLEAR_SELECTION => ("선택 해제", "Clear selection", "清除选择"),
        CANCEL_REASON => ("이유", "Reason", "原因"),
        CANCEL_TITLE_ONE => ("{title}을(를) 취소할까요?", "Cancel {title}?", "要取消“{title}”吗？"),
        CANCEL_TITLE_MANY => ("항목 {n}개를 취소할까요?", "Cancel {n} items?", "要取消 {n} 个事项吗？"),
        CANCEL_WHY => ("봇이 이유를 봅니다. 아무것도 지워지지 않습니다.", "The bot sees the reason. Nothing is deleted.", "机器人会看到此原因。不会删除任何内容。"),
        KEEP => ("유지", "Keep", "保留"),
        CANCEL_CONFIRM_ONE => ("항목 취소", "Cancel item", "取消事项"),
        CANCEL_CONFIRM_MANY => ("{n}개 취소", "Cancel {n}", "取消 {n} 个"),
        STALE_REASON => ("{n}일 동안 활동이 없습니다.", "No activity for {n} days.", "{n} 天没有活动。"),
        STALE_CONFIRM_ONE => ("오래된 항목 1개를 취소할까요?", "Cancel 1 stale item?", "要取消 1 个长期无活动的事项吗？"),
        STALE_CONFIRM_MANY => ("오래된 항목 {n}개를 취소할까요?", "Cancel {n} stale items?", "要取消 {n} 个长期无活动的事项吗？"),
        STALE_CONFIRM_WHY => ("봇에게 보내는 이유: “{reason}” 아무것도 지워지지 않습니다.", "Reason sent to the bot: “{reason}” Nothing is deleted.", "发送给机器人的原因：“{reason}”。不会删除任何内容。"),
        CHAT => ("채팅", "Chat", "聊天"),
        CHAT_FALLBACK => ("채팅", "Chat", "聊天"),
        ITEM_NAV => ("항목 {index}/{total}", "Item {index} of {total}", "第 {index} 项，共 {total} 项"),
        PREV_ITEM => ("이전 항목", "Previous item", "上一个事项"),
        NEXT_ITEM => ("다음 항목", "Next item", "下一个事项"),
        STOP => ("중지", "Stop", "停止"),
        STOP_NAMED => ("{name} 중지", "Stop {name}", "停止 {name}"),
        PR_NUMBER => ("PR #{n}", "PR #{n}", "PR #{n}"),
        WORKER_FALLBACK => ("워커 #{id}", "Worker #{id}", "工作者 #{id}"),
        FIELD_TITLE => ("제목", "title", "标题"),
        FIELD_DESCRIPTION => ("설명", "description", "描述"),
        FIELD_DONE_MEANS => ("완료 조건", "done means", "完成标准"),
        CHANGED_FIELD => ("{field}을(를) 바꿈", "changed {field}", "更改了“{field}”"),
        WORKER_STARTED => ("워커 시작:", "Worker started:", "工作者已启动："),
        WORKER_FINISHED => ("워커 끝남:", "Worker finished:", "工作者已完成："),
        WORKER_STOPPED => ("워커 멈춤:", "Worker stopped:", "工作者已停止："),
        SHOW_EARLIER => ("이전 활동 보기", "Show earlier", "显示更早的"),
        PREV_QUESTION => ("이전 질문", "Previous question", "上一个问题"),
        NEXT_QUESTION => ("다음 질문", "Next question", "下一个问题"),
        STEP_OF => ("{n}/{total}", "{n} of {total}", "第 {n} 个，共 {total} 个"),
        NOT_SENT_YET => ("아직 안 보냄", "not sent yet", "尚未发送"),
        HELD_ONE => ("보내지 않은 답 1개", "1 answer not sent yet", "1 个回答尚未发送"),
        HELD_MANY => ("보내지 않은 답 {n}개", "{n} answers not sent yet", "{n} 个回答尚未发送"),
        SEND_NOW => ("지금 보내기", "Send now", "立即发送"),
        REPLY_OR_PICK => ("직접 답하거나 선택지를 고르세요", "Reply in your own words, or pick an option", "用自己的话回复，或选择一个选项"),
        REPLY_TO => ("{name}에게 답하기…", "Reply to {name}…", "回复 {name}…"),
        ADD_COMMENT => ("댓글 추가…", "Add a comment…", "添加评论..."),
        REPLYING_TO => ("답하는 질문:", "Replying to:", "回复："),
        SHOW_QUESTION => ("질문 보기", "Show question", "显示问题"),
        HIDE => ("숨기기", "Hide", "隐藏"),
        ATTACH => ("파일 첨부", "Attach files", "添加附件"),
        CLIPBOARD_IMAGE_SAVE_FAILED => ("클립보드 이미지를 저장하지 못했습니다.", "Could not save the clipboard image.", "无法保存剪贴板中的图片。"),
        REMOVE_ATTACHMENT => ("{name} 빼기", "Remove {name}", "移除 {name}"),
        ATTACHED => ("첨부:", "Attached:", "已附加："),
        NEED_CHAT => ("{name}와(과)의 채팅", "Your chat with {name}", "你与 {name} 的聊天"),
        NEED_PERMISSION => ("권한 필요", "Permission needed", "需要权限"),
        NEED_WAITING => ("답을 기다리는 중", "Waiting for you", "等待你处理"),
        NEED_OPEN => ("열기", "Open", "打开"),
        NEED_OPEN_NAMED => ("{name} 열기", "Open {name}", "打开 {name}"),
        NEED_CONNECTOR => ("{name}에 다시 로그인하거나 고쳐야 합니다.", "{name} needs you to sign in again or fix it.", "{name} 需要你重新登录或进行修复。"),
        NEED_ACCESS => ("{person}님이 접근을 요청함", "{person} asked for access", "{person} 请求访问权限"),
        NEED_REVIEW => ("검토", "Review", "评审"),
        NEED_ACTION_FOR => ("{action}: {title}", "{action}: {title}", "{action}：{title}"),
        ADD => ("추가", "Add", "添加"),
        ADDED => ("추가됨", "Added", "已添加"),
        ADD_CONNECTOR => ("커넥터 추가", "Add a connector", "添加连接器"),
        ADD_TO => ("{bot}에 추가", "Add to {bot}", "添加到 {bot}"),
        SEARCH_APPS => ("앱 검색", "Search apps", "搜索应用"),
        ALL_APPS => ("모든 앱", "All apps", "所有应用"),
        ADDED_TO => ("{bot}에 추가된 앱", "Added to {bot}", "已添加到 {bot}"),
        MANAGE => ("관리", "Manage", "管理"),
        NO_APPS => ("일치하는 앱이 없습니다.", "No apps match.", "没有匹配的应用。"),
        CAT_CODING => ("코딩", "Coding", "编程"),
        CAT_CHAT => ("채팅", "Chat", "聊天"),
        CAT_DOCS => ("문서와 프로젝트", "Docs and projects", "文档与项目"),
        CAT_MAIL => ("메일과 회의", "Mail and meetings", "邮件与会议"),
        CAT_MORE => ("더 많은 앱", "More apps", "更多应用"),
        CONNECTORS_EMPTY => ("사람들이 Slack, GitHub, Linear에서 {name}에게 말을 걸게 하고, Google과 다른 앱에서 일하게 하세요.", "Let people reach {name} in Slack, GitHub and Linear, and let it work in your Google and other apps.", "让人们可以通过 Slack、GitHub 和 Linear 联系 {name}，并让它在你的 Google 及其他应用中工作。"),
        // Domain C parity additions
        YESTERDAY_AT => ("어제 {time}", "Yesterday {time}", "昨天 {time}"),
        STATUS_WAITING => ("대기 중", "Waiting", "等待中"),
        WAIT_ON_TITLE_ONE => ("{title}이(가) 무엇을 기다리고 있나요?", "What is {title} waiting on?", "“{title}”在等待什么？"),
        WAIT_ON_TITLE_MANY => ("항목 {n}개가 무엇을 기다리고 있나요?", "What are {n} items waiting on?", "{n} 个事项在等待什么？"),
        WAIT_ON_PLACEHOLDER => ("기다리는 대상", "Waiting on", "正在等待"),
        WAIT_ON_CONFIRM => ("대기 중으로 설정", "Set Waiting", "设为等待中"),
        WAIT_ON_CARD_TITLE => ("대기 중", "Waiting on", "正在等待"),
        WAIT_ON_CANCEL => ("취소", "Cancel", "取消"),
        HELD_SEND_ANYWAY_ONE => ("아직 보내지 않은 답 1개, ", "1 answer not sent yet, ", "还有 1 个回答尚未发送，"),
        HELD_SEND_ANYWAY_MANY => ("아직 보내지 않은 답 {n}개, ", "{n} answers not sent yet, ", "还有 {n} 个回答尚未发送，"),
        SEND_ANYWAY => ("그냥 보내기", "send anyway", "仍然发送"),
        ASK_SKIPPED => ("건너뜀", "Skipped", "已跳过"),
        ASK_REPLACED => ("새 질문으로 대체됨", "Replaced by a newer question", "已由较新的问题取代"),
        ADD_TO_CHAT => ("채팅에 추가", "Add to chat", "添加到聊天"),
        COMMENT_NOT_SENT => ("전송되지 않음.", "Not sent.", "未发送"),
        COMMENT_RETRY => ("다시 시도", "Retry", "重试"),
        COMMENT_DISCARD => ("버리기", "Discard", "放弃"),
        COMMENT_DICTATE => ("음성 입력", "Dictate", "语音输入"),
        WORKER_STOP_OFFLINE => ("호스트 연결 끊김", "host disconnected", "主机已断开连接"),
        WORKER_STOP_NO_SESSION => ("세션 종료됨", "session ended", "会话已结束"),
        LINKS_TITLE => ("첨부와 작업", "Attachments and work", "附件与工作"),
        LINKS_COUNT => ("{n}개", "{n}", "{n}"),
        LINKS_LABEL => ("첨부와 작업 {n}개", "Attachments and work, {n} items", "附件与工作，{n} 个事项"),
        CHAT_OPEN => ("열기", "Open", "打开"),
        CHAT_DELETE => ("채팅 삭제", "Delete chat", "删除聊天"),
        CHAT_NEW_TAG => ("신규", "New", "新增"),
        CHAT_SHOW_MORE_WORKERS => ("{n}개 더 보기", "Show {n} more", "再显示 {n} 个"),
        CHAT_SHOW_FEWER => ("접기", "Show fewer", "收起"),
        CHAT_SHOW_OLDER => ("이전 채팅 {n}개 더 보기", "Show {n} older", "再显示 {n} 条更早记录"),
        CHAT_WAITING_COUNT => ("{n}개 대기", "{n} waiting", "{n} 个等待中"),
        CHAT_WORKERS_HEADING => ("워커", "Workers", "工作者"),
        CHAT_CHATS_HEADING => ("채팅", "Chats", "聊天"),
        CHAT_ASKING_BOT => ("{name}에게 묻는 중", "Asking {name}", "正在向 {name} 提问"),
        CHAT_NEEDS_YOU => ("확인 필요", "Needs you", "需要你处理"),
        CHAT_EMPTY_HINT => ("사이드 채팅, Slack·Linear 스레드, 자동화 실행이 시작된 워커와 함께 여기에 표시됩니다.", "Side chats, Slack and Linear threads and automation runs show up here, each with the workers it starts.", "支线聊天、Slack 和 Linear 话题以及自动化运行都会显示在这里，并列出各自启动的工作者。"),
        WEBHOOKS_NAME => ("웹훅", "Webhooks", "Webhook"),
        WEBHOOKS_COPY_URL => ("URL 복사", "Copy URL", "复制网址"),
        WEBHOOKS_COPIED => ("복사됨", "Copied", "已复制"),
        WEBHOOKS_HOOK_COUNT => ("훅 {n}개", "Hooks: {n}", "Webhook 数量：{n}"),
        WEBHOOKS_ADD_IN_CHAT => ("채팅에서 추가", "Add in chat", "在聊天中添加"),
        WEBHOOKS_ADD_DRAFT => ("다음 이벤트를 받는 웹훅을 설정해 줘: ", "Set up a webhook that ", "设置一个 Webhook，让它"),
        CONN_RECONNECT_HINT => ("인증이 만료되었거나 연결이 끊어졌습니다. 다시 연결해 주세요.", "Sign-in expired or disconnected. Reconnect to resume.", "登录已过期或连接已断开。请重新连接以继续。"),
        CONN_REMOTE_HOST_NOTICE => ("원격 호스트({host})에서 실행되는 커넥터입니다. 호스트가 온라인일 때 변경이 반영됩니다.", "Connectors run on {host}. Changes apply while that host is online.", "连接器运行在 {host} 上。该主机在线时更改才会生效。"),
        CONN_GITHUB_REFRESH => ("새로고침", "Refresh", "刷新"),
        CONN_GOOGLE_NEW_APP_HINT => ("새 Google 앱을 설정하려면 Google Cloud Console에서 데스크톱 OAuth 클라이언트 JSON을 받아 선택하세요.", "To set up a new Google app, download a Desktop OAuth client JSON from Google Cloud Console and pick it here.", "要设置新的 Google 应用，请从 Google Cloud Console 下载桌面端 OAuth 客户端 JSON，并在此处选择。"),
        LOOK_STEPS_CHECKING => ("둘러보기 진행 중…", "Looking around…", "正在巡视…"),
        LOOK_STEPS_TOGGLE => ("둘러보기 단계 보기", "Toggle look steps", "切换巡视步骤"),
        CHAT_HOME_TITLE => ("홈 채팅", "Home Chat", "主聊天"),
    }
    bot_item_ux {
        REPLY_BTN => ("답하기", "Reply", "回复"),
        HM_YOU_SUBJECT => ("내가", "You", "你"),
        CHANGED_FIELD => ("{field} 바꿈", "changed {field}", "更改了“{field}”"),
        NEEDS_REPLY_TITLE => ("답이 필요합니다", "Needs your reply", "需要你的回复"),
        NEEDS_REPLY_BODY => ("답하면 {bot} 작업이 다시 이어집니다.", "Replying resumes {bot}.", "回复后，{bot} 会继续工作。"),
        PICK_CHOICE_TITLE => ("선택지를 고르세요", "Pick an option", "选择一个选项"),
        PICK_CHOICE_BODY => ("고르거나 직접 답하면 {bot} 작업이 다시 이어집니다.", "Pick one, or reply in your own words, to resume {bot}.", "选择一个选项，或用自己的话回复，即可让 {bot} 继续运行。"),
        TYPE_OWN_ANSWER => ("직접 답하기", "Type your own answer", "输入你自己的回答"),
        CHOICE_ANSWER => ("{n}번: {choice}", "Option {n}: {choice}", "选项 {n}：{choice}"),
        QUICK_PROCEED => ("진행해줘", "Proceed", "继续"),
        QUICK_PROCEED_SEND => ("진행해 주세요.", "Please proceed.", "请继续。"),
        QUICK_MARK_DONE => ("완료 처리", "Mark done", "标记为完成"),
        QUICK_SNOOZE => ("미루기", "Snooze", "暂缓"),
        QUOTE_IN_COMMENT => ("댓글에 인용", "Quote in comment", "在评论中引用"),
        REPLY_TO_QUESTION => ("질문에 답하기", "Reply to question", "回复问题"),
        WAITING_NEEDS_YOU_DISABLED => ("대기 중 (먼저 질문에 답하세요)", "Waiting (answer the question first)", "等待中（请先回答问题）"),
        MULTI_HINT => ("여러 개를 고를 수 있습니다", "Pick one or more", "选择一个或多个"),
        MULTI_SEND => ("선택 보내기", "Send selection", "发送所选内容"),
        SENDING => ("보내는 중…", "Sending…", "正在发送…"),
    }
    chat_work {
        STRIP => ("이 봇의 활성 작업", "This bot's active tasks", "此机器人的活动任务"),
        STRIP_NEEDS_YOU => ("결정 {n}", "Decide {n}", "待决策 {n}"),
        STRIP_WORKING => ("실행 중 {n}", "Running {n}", "运行中 {n}"),
        STRIP_WAITING => ("대기 {n}", "Waiting {n}", "等待中 {n}"),
        STRIP_OPEN => ("작업실 열기", "Open workroom", "打开工作间"),
        STRIP_OPEN_STATUS => ("{status}, 작업실에서 보기", "{status}, show in workroom", "{status}，在工作间中查看"),
        OPEN_ITEM => ("#{n} {title}, 작업실에서 열기", "#{n} {title}, open in workroom", "#{n} {title}，在工作间中打开"),
        OPEN_ITEM_STATUS => ("#{n} {title}, {status}, 작업실에서 열기", "#{n} {title}, {status}, open in workroom", "#{n} {title}，{status}，在工作间中打开"),
        MORE_TAGS => ("+{n}", "+{n}", "+{n}"),
        MOVE_MERGE => ("기존 작업에 합치기", "Merge into current work", "合并到当前工作"),
        MOVE_SPLIT => ("별도 작업으로 분리", "Split into its own work", "拆分为单独工作"),
        MOVE_MERGED => ("메인 채팅에 합쳤습니다", "Merged into the main chat", "已合并到主聊天"),
        MOVE_WAS_SPLIT => ("별도 작업으로 분리했습니다", "Now runs as its own work", "现已作为单独工作运行"),
        MOVE_REFUSED => ("지금은 옮길 수 없는 작업입니다", "This work can't be moved now", "此工作目前无法移动"),
        MOVE_DAEMON_OUTDATED => ("작업을 옮기려면 데몬을 재시작해 업데이트하세요", "Restart the daemon to update it, then you can move work", "请重启守护进程以更新，之后即可移动工作"),
        DECISION_TASK => ("작업", "Task", "任务"),
        DECISION_ASKED => ("요청 시각", "Asked", "请求时间"),
        DECISION_STEP => ("질문 {n}/{count}", "Question {n} of {count}", "问题 {n}/{count}"),
        DECISION_MORE => ("결정 {n}건 더 보기", "{n} more to decide", "还有 {n} 项待决策"),
        DECISION_FAILED => ("전송 실패", "Not sent", "发送失败"),
        OPTION_RECOMMENDED => ("{option}, 추천", "{option}, recommended", "{option}（推荐）"),
        ARTIFACT_OPEN => ("{name} 열기", "Open {name}", "打开 {name}"),
        ARTIFACT_SHARED => ("아티팩트", "Artifact", "产物"),
        ARTIFACT_LINK => ("링크", "Link", "链接"),
        ARTIFACT_FILE => ("파일", "File", "文件"),
        ARTIFACT_MISSING => ("찾을 수 없음", "Not found", "未找到"),
    }
}

/// Korean particles that change with the final consonant (받침) of the word before them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KoParticle {
    /// 이 / 가
    IGa,
    /// 을 / 를
    EulReul,
    /// 과 / 와
    GwaWa,
    /// 으로 / 로 (ㄹ 받침도 로)
    EuroRo,
    /// 은 / 는
    EunNeun,
}

/// Whether `word` ends in a final consonant when read in Korean, and whether that consonant
/// is ㄹ. `None` when it cannot tell (symbols, unknown scripts).
fn ko_final_consonant(word: &str) -> Option<(bool, bool)> {
    let trimmed = word.trim_end_matches(|c: char| {
        c.is_whitespace() || matches!(c, ')' | ']' | '"' | '\'' | '”' | '’' | '」' | '』')
    });
    let last = trimmed.chars().last()?;
    if ('\u{ac00}'..='\u{d7a3}').contains(&last) {
        let jong = (u32::from(last) - 0xac00) % 28;
        return Some((jong != 0, jong == 8));
    }
    let prev_is_letter = trimmed
        .chars()
        .rev()
        .nth(1)
        .is_some_and(|c| c.is_ascii_alphabetic());
    match last.to_ascii_lowercase() {
        // 영, 일, 삼, 육, 칠, 팔 end in a consonant; 일, 칠, 팔 in ㄹ.
        '0' | '3' | '6' => Some((true, false)),
        '1' | '7' | '8' => Some((true, true)),
        '2' | '4' | '5' | '9' => Some((false, false)),
        // A word reads as a word: Krill (ㄹ), Grok, Slack, Bot, Team end in a consonant;
        // Codex, Claude, Gemini, Docker in a vowel.
        'l' if prev_is_letter => Some((true, true)),
        'm' | 'n' | 'k' | 'p' | 'b' | 't' if prev_is_letter => Some((true, false)),
        c if c.is_ascii_alphabetic() && prev_is_letter => Some((false, false)),
        // A lone letter reads as its name: 엘, 알 end in ㄹ; 엠, 엔 in another consonant.
        'l' | 'r' => Some((true, true)),
        'm' | 'n' => Some((true, false)),
        c if c.is_ascii_alphabetic() => Some((false, false)),
        _ => None,
    }
}

/// The particle for `word` (`크릴` + [`KoParticle::IGa`] is `이`, `Grok` is `이`, `Codex` is `가`).
/// Falls back to the combined form (`이(가)`) when the word's ending cannot be read.
#[must_use]
pub fn ko_particle(word: &str, particle: KoParticle) -> &'static str {
    let Some((batchim, rieul)) = ko_final_consonant(word) else {
        return match particle {
            KoParticle::IGa => "이(가)",
            KoParticle::EulReul => "을(를)",
            KoParticle::GwaWa => "과(와)",
            KoParticle::EuroRo => "(으)로",
            KoParticle::EunNeun => "은(는)",
        };
    };
    match (particle, batchim) {
        (KoParticle::IGa, true) => "이",
        (KoParticle::IGa, false) => "가",
        (KoParticle::EulReul, true) => "을",
        (KoParticle::EulReul, false) => "를",
        (KoParticle::GwaWa, true) => "과",
        (KoParticle::GwaWa, false) => "와",
        (KoParticle::EuroRo, true) if !rieul => "으로",
        (KoParticle::EuroRo, _) => "로",
        (KoParticle::EunNeun, true) => "은",
        (KoParticle::EunNeun, false) => "는",
    }
}

/// `word` followed by its particle (`크릴이`, `Codex가`).
#[must_use]
pub fn with_ko_particle(word: &str, particle: KoParticle) -> String {
    format!("{word}{}", ko_particle(word, particle))
}

/// Words a bot uses to tag a numbered choice as the one it recommends, e.g. `(1, 추천)`.
pub const CHOICE_RECOMMENDED_MARKERS: &[&str] =
    &["추천", "권장", "recommended", "recommend", "suggested"];

/// Words a bot puts between inline numbered choices (`(1) A vs (2) B`, `(1) A 또는 (2) B`).
pub const CHOICE_JOINERS: &[&str] = &["vs.", "vs", "versus", "or", "또는", "아니면", "혹은"];

/// Tails a bot adds after the last inline choice that are not part of it
/// (`(2) B 결정 요청.`, `(2) B 중 선택해 주세요`).
pub const CHOICE_TRAILERS: &[&str] = &[
    "결정 요청",
    "선택 요청",
    "결정을 요청",
    "중 선택해 주세요",
    "중 선택",
    "중 결정",
    "중에서 골라 주세요",
    "중 하나를 골라 주세요",
    "please decide",
    "please choose",
    "which one?",
];

#[cfg(test)]
mod ko_particle_tests {
    use super::{KoParticle, ko_particle, with_ko_particle};

    #[test]
    fn particles_follow_the_final_consonant() {
        assert_eq!(with_ko_particle("크릴", KoParticle::IGa), "크릴이");
        assert_eq!(with_ko_particle("비서", KoParticle::IGa), "비서가");
        assert_eq!(with_ko_particle("항목", KoParticle::EulReul), "항목을");
        assert_eq!(with_ko_particle("메모리", KoParticle::EulReul), "메모리를");
        assert_eq!(with_ko_particle("SOUL", KoParticle::GwaWa), "SOUL과");
        assert_eq!(with_ko_particle("Codex", KoParticle::GwaWa), "Codex와");
        assert_eq!(with_ko_particle("Grok", KoParticle::EuroRo), "Grok으로");
        assert_eq!(with_ko_particle("크릴", KoParticle::EuroRo), "크릴로");
        assert_eq!(with_ko_particle("Claude", KoParticle::EuroRo), "Claude로");
        assert_eq!(with_ko_particle("봇 3", KoParticle::EunNeun), "봇 3은");
        assert_eq!(ko_particle("…", KoParticle::IGa), "이(가)");
    }
}

fn is_last_value_suffix(value: &str) -> bool {
    let trimmed = value.trim();
    matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "last successful value" | "last known value"
    ) || matches!(trimmed, "마지막 성공 값" | "마지막 확인 값")
}

fn find_catalog_message(trimmed: &str) -> Option<Message> {
    ALL.iter()
        .chain(link_ui::ALL.iter())
        .copied()
        .find(|key| key.ko == trimmed || key.en == trimmed)
}

fn is_account_or_usage_error(lower: &str, trimmed: &str) -> bool {
    lower.contains("usage api")
        || trimmed.contains("사용량 api")
        || lower.contains("account")
        || trimmed.contains("계정")
}

fn has_internal_diagnostic_marker(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.contains("usage api")
        || lower.contains("사용량 api")
        || lower.contains("(os error")
        || lower.contains("os error ")
        || lower.contains("feat_")
        || lower.contains(".sock")
        || lower.contains("http 4")
        || lower.contains("http 5")
        || lower.contains("(http ")
        || lower.contains("(401)")
        || lower.contains("(403)")
        || lower.contains("(429)")
}

fn translate_daemon_notice_atom(trimmed: &str, lang: Language) -> Option<String> {
    let lower = trimmed.to_ascii_lowercase();
    let key = match lower.as_str() {
        "tailscale 백업 주소를 열 수 없습니다 — tailscale 연결을 확인하세요"
        | "can't open the tailscale backup address. check your tailscale connection" => {
            catalog::daemon_notice::TAILSCALE_BACKUP
        }
        "tailscale is not connected" => catalog::daemon_notice::TAILSCALE_NOT_CONNECTED,
        "tailscale serve stopped" => catalog::daemon_notice::TAILSCALE_SERVE_STOPPED,
        "모바일 릴레이에 연결하지 못했습니다 — 네트워크 확인 후 다시 시도"
        | "couldn't connect to the mobile relay. check your network and try again" => {
            catalog::daemon_notice::RELAY_FAILED
        }
        "invalid relay response" | "invalid relay status" | "unexpected relay account response" => {
            catalog::daemon_notice::RELAY_INVALID_RESPONSE
        }
        "relay request failed" | "relay account request failed" => {
            catalog::daemon_notice::RELAY_REQUEST_FAILED
        }
        "mobile ipc worker unavailable" | "mobile relay ipc worker unavailable" => {
            catalog::daemon_notice::MOBILE_WORKER_UNAVAILABLE
        }
        "pipito is not running" => catalog::daemon_notice::VOICE_PIPITO_NOT_RUNNING,
        "pipito is not installed" => catalog::daemon_notice::VOICE_PIPITO_NOT_INSTALLED,
        "invalid pipito health response" => catalog::daemon_notice::VOICE_PIPITO_INVALID_RESPONSE,
        "empty audio recording" | "no audio captured from microphone" => {
            catalog::daemon_notice::VOICE_EMPTY_AUDIO
        }
        "recording too long" => catalog::daemon_notice::VOICE_TOO_LONG,
        "krilld does not support voice rpc (restart daemon to update)"
        | "krilld does not support feat_control" => catalog::daemon_notice::VOICE_DAEMON_OUTDATED,
        "audio capture initialization failed" | "failed to create audio event" => {
            catalog::daemon_notice::VOICE_MIC_UNAVAILABLE
        }
        "unexpected reply for voicerequest"
        | "unexpected voice status reply"
        | "unexpected voice warm reply"
        | "unexpected voice config reply"
        | "unexpected voice config update reply"
        | "unexpected voice feedback reply"
        | "unexpected voice transcribe reply"
        | "unexpected chunked transcribe reply"
        | "chunked transcription finished without result" => {
            catalog::daemon_notice::VOICE_UNEXPECTED_REPLY
        }
        "google oauth sign-in cancelled" | "oauth sign-in cancelled" => {
            catalog::daemon_notice::OAUTH_CANCELLED
        }
        "google oauth callback timed out" | "mcp oauth sign-in timed out awaiting callback" => {
            catalog::daemon_notice::OAUTH_TIMED_OUT
        }
        "google access token expired and no refresh token is stored" => {
            catalog::daemon_notice::GOOGLE_TOKEN_EXPIRED
        }
        "mcp oauth server does not support required pkce s256" => {
            catalog::daemon_notice::MCP_PKCE_UNSUPPORTED
        }
        "github token not set and gh cli fallback is disabled" => {
            catalog::daemon_notice::GITHUB_TOKEN_MISSING
        }
        "gh cli timed out" => catalog::daemon_notice::GH_TIMED_OUT,
        "linear api key not configured in secret vault" => {
            catalog::daemon_notice::LINEAR_KEY_MISSING
        }
        "composio api key not configured in secret vault" => {
            catalog::daemon_notice::COMPOSIO_KEY_MISSING
        }
        "bot is not set up" => catalog::daemon_notice::BOT_NOT_SET_UP,
        "bot is paused" => catalog::daemon_notice::TASK_BOT_PAUSED,
        "item is already closed" => catalog::daemon_notice::TASK_CLOSED,
        "item is handled by an orchestration worker" => catalog::daemon_notice::TASK_HELD_BY_WORKER,
        "item has no parallel work to merge" => catalog::daemon_notice::TASK_NOT_PARALLEL,
        "item already has its own parallel work" => catalog::daemon_notice::TASK_ALREADY_PARALLEL,
        "earlier conversation could not be read and was not carried over" => {
            catalog::daemon_notice::BOT_HISTORY_UNREADABLE
        }
        "paste refused: the program does not use bracketed paste" => {
            catalog::daemon_notice::PASTE_REFUSED_NO_BRACKETED
        }
        "verified model changes are unavailable on windows. keep chatting with the current model." => {
            catalog::daemon_notice::COMPOSER_MODEL_WIN_UNAVAILABLE
        }
        "refresh failed" => catalog::daemon_notice::USAGE_REFRESH_FAILED,
        "rate limited" => catalog::daemon_notice::USAGE_RATE_LIMITED,
        "사용량 자격증명 읽기 실패" | "failed to read usage credentials" => {
            catalog::daemon_notice::USAGE_CREDENTIALS
        }
        "사용량 자격증명 만료 — 해당 계정 cli에서 갱신하거나 다시 로그인하세요"
        | "usage credentials expired. refresh them in that account's cli or sign in again" => {
            catalog::daemon_notice::USAGE_EXPIRED
        }
        "사용량 요청 구성 실패" | "failed to build the usage request" => {
            catalog::daemon_notice::USAGE_REQUEST
        }
        "사용량 api 연결·전송 실패" | "usage api connection failed" => {
            catalog::daemon_notice::USAGE_TRANSPORT
        }
        "사용량 api 인증 거절(http 401) — 계정 로그인을 확인하세요"
        | "usage api rejected the sign-in (http 401). check the account login" => {
            catalog::daemon_notice::USAGE_HTTP_401
        }
        "사용량 api 접근 거절(http 403)"
        | "usage api denied access (http 403)"
        | "usage api returned http 403" => catalog::daemon_notice::USAGE_HTTP_403,
        "사용량 api 응답 해석 실패" | "failed to read the usage api response" => {
            catalog::daemon_notice::USAGE_RESPONSE
        }
        "사용량 조회 작업 실패" | "usage lookup failed" => {
            catalog::daemon_notice::USAGE_INTERNAL
        }
        "사용량 api 요청 제한(429)"
        | "usage api rate limited (429)"
        | "usage api rate limited (http 429); wait and retry" => {
            catalog::daemon_notice::USAGE_RATE_LIMITED
        }
        "마지막 성공 값" | "last successful value" | "last known value" => {
            catalog::daemon_notice::USAGE_LAST_VALUE
        }
        "remote host disconnected" => catalog::settings::REMOTE_HOST_DISCONNECTED,
        "feat_usage not negotiated"
        | "daemon does not support this account extension; restart daemon" => {
            catalog::settings::ACCOUNTS_DAEMON_RESTART_REQUIRED
        }
        "daemon closed usage stream" | "broken pipe" | "not connected" | "daemon not connected" => {
            catalog::settings::IO_CONNECTION_LOST
        }
        "account handoff cancellation requires the daemon"
        | "session account switching requires the daemon" => {
            catalog::settings::ACCOUNTS_DAEMON_REQUIRED
        }
        "new account missing from daemon reply" | "new account profile missing" => {
            catalog::settings::ACCOUNTS_PROFILE_MISSING
        }
        "unexpected account reply" | "unexpected account input recovery reply" => {
            catalog::settings::ACCOUNTS_ACTION_FAILED
        }
        "provider executable not found" => catalog::settings::PROVIDER_CLI_NOT_FOUND,
        "timed out" | "operation timed out" => catalog::settings::IO_TIMED_OUT,
        "connection refused" => catalog::settings::IO_CONNECTION_REFUSED,
        "permission denied" => catalog::settings::IO_PERMISSION_DENIED,
        _ => {
            let is_usage = lower.contains("usage") || trimmed.contains("사용량");
            if lower.starts_with("pipito transcribe failed")
                || lower.starts_with("invalid pipito transcribe response")
            {
                catalog::daemon_notice::VOICE_TRANSCRIBE_FAILED
            } else if lower.starts_with("pipito learn failed") {
                catalog::daemon_notice::VOICE_LEARN_FAILED
            } else if lower.starts_with("microphone start failed") {
                catalog::daemon_notice::VOICE_MIC_START_FAILED
            } else if lower.starts_with("microphone unavailable")
                || lower.starts_with("microphone buffer enqueue failed")
                || lower.starts_with("microphone capture unavailable")
            {
                catalog::daemon_notice::VOICE_MIC_UNAVAILABLE
            } else if lower.starts_with("tailscale https setup failed") {
                catalog::daemon_notice::TAILSCALE_HTTPS_FAILED
            } else if lower.starts_with("tailscale serve exited") {
                catalog::daemon_notice::TAILSCALE_SERVE_STOPPED
            } else if lower.starts_with("krilld does not support feat_bots") {
                catalog::daemon_notice::BOTS_DAEMON_OUTDATED
            } else if lower.starts_with("unexpected daemon response")
                || (lower.starts_with("unexpected ") && lower.contains(" response:"))
            {
                catalog::daemon_notice::BOTS_UNEXPECTED_REPLY
            } else if lower.starts_with("gh cli exited non-zero") {
                catalog::daemon_notice::GH_FAILED
            } else if lower.starts_with("github api rate limited") {
                catalog::daemon_notice::GITHUB_RATE_LIMITED
            } else if lower.starts_with("linear authentication rejected") {
                catalog::daemon_notice::LINEAR_AUTH_REJECTED
            } else if lower.starts_with("composio api key rejected") {
                catalog::daemon_notice::COMPOSIO_KEY_REJECTED
            } else if lower.contains("rejected credentials (http ") {
                catalog::daemon_notice::CREDENTIALS_REJECTED
            } else if !is_usage && lower.contains("rate limited (http 429)") {
                catalog::daemon_notice::SERVICE_RATE_LIMITED
            } else if lower.starts_with("bot not found:") {
                catalog::daemon_notice::BOT_NOT_FOUND
            } else if lower.ends_with(" is already running") {
                catalog::daemon_notice::BOT_ALREADY_RUNNING
            } else if lower.starts_with("group '") && lower.ends_with("has no active member bots") {
                catalog::daemon_notice::GROUP_NO_ACTIVE_BOTS
            } else if is_usage && (lower.contains("401") || lower.contains("rejected the sign-in"))
            {
                catalog::daemon_notice::USAGE_HTTP_401
            } else if is_usage && (lower.contains("403") || lower.contains("denied access")) {
                catalog::daemon_notice::USAGE_HTTP_403
            } else if is_usage && (lower.contains("429") || lower.contains("rate limit")) {
                catalog::daemon_notice::USAGE_RATE_LIMITED
            } else if is_usage && lower.contains("credentials expired") {
                catalog::daemon_notice::USAGE_EXPIRED
            } else if is_usage && (lower.contains("credential") || trimmed.contains("자격증명"))
            {
                catalog::daemon_notice::USAGE_CREDENTIALS
            } else if is_usage
                && (lower.contains("connection failed")
                    || lower.contains("transport")
                    || trimmed.contains("연결"))
            {
                catalog::daemon_notice::USAGE_TRANSPORT
            } else if is_usage && (lower.contains("response") || trimmed.contains("응답")) {
                catalog::daemon_notice::USAGE_RESPONSE
            } else if is_usage
                && (lower.contains("build the usage request") || trimmed.contains("요청 구성"))
            {
                catalog::daemon_notice::USAGE_REQUEST
            } else if lower.contains("usage api")
                || lower.contains("사용량 api")
                || lower.starts_with("usage lookup")
            {
                catalog::daemon_notice::USAGE_INTERNAL
            } else {
                return None;
            }
        }
    };
    Some(key.in_language(lang).to_owned())
}

pub fn translate_daemon_notice_in(value: &str, lang: Language) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((reason, suffix)) = trimmed.rsplit_once(" — ")
        && is_last_value_suffix(suffix)
    {
        let reason_trimmed = reason.trim();
        let reason_msg = translate_daemon_notice_atom(reason_trimmed, lang)
            .or_else(|| {
                find_catalog_message(reason_trimmed).map(|k| k.in_language(lang).to_owned())
            })
            .unwrap_or_else(|| {
                if has_internal_diagnostic_marker(reason_trimmed) {
                    catalog::daemon_notice::USAGE_INTERNAL
                        .in_language(lang)
                        .to_owned()
                } else {
                    reason_trimmed.to_owned()
                }
            });
        return Some(format!(
            "{reason_msg} ({})",
            catalog::daemon_notice::USAGE_LAST_VALUE.in_language(lang),
        ));
    }
    if let Some(rest) = trimmed
        .strip_prefix("Tailscale HTTPS setup failed: ")
        .or_else(|| trimmed.strip_prefix("tailscale https setup failed: "))
    {
        let raw_detail = rest
            .split_once(". Check that Tailscale is running")
            .map_or(rest, |(head, _)| head)
            .trim();
        let prefix = catalog::daemon_notice::TAILSCALE_HTTPS_FAILED.in_language(lang);
        if raw_detail.is_empty() {
            return Some(prefix.to_owned());
        }
        let localized_detail =
            translate_daemon_notice_atom(raw_detail, lang).unwrap_or_else(|| raw_detail.to_owned());
        return Some(format!("{prefix}: {localized_detail}"));
    }
    if let Some(rest) = trimmed
        .strip_prefix("Tailscale Serve exited")
        .or_else(|| trimmed.strip_prefix("tailscale serve exited"))
        && let Some((_, detail)) = rest.split_once(": ")
        && !detail.trim().is_empty()
    {
        let prefix = catalog::daemon_notice::TAILSCALE_SERVE_STOPPED.in_language(lang);
        return Some(format!("{prefix}: {}", detail.trim()));
    }
    translate_daemon_notice_atom(trimmed, lang)
}

pub fn translate_daemon_notice(value: &str) -> Option<String> {
    translate_daemon_notice_in(value, language())
}

fn is_session_id_prefix(trimmed: &str) -> bool {
    trimmed
        .strip_prefix("Session ")
        .and_then(|rest| rest.split_once(':'))
        .is_some_and(|(id, _)| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()))
}

fn try_sanitize_handoff_error_in(trimmed: &str, lang: Language) -> Option<String> {
    let lower = trimmed.to_ascii_lowercase();
    let key = if lower.contains("was retained") {
        catalog::settings::HANDOFF_RETAINED
    } else if is_session_id_prefix(trimmed)
        || lower.contains("could not resume")
        || lower.contains("could not retire")
    {
        catalog::settings::HANDOFF_PRESERVED
    } else if lower.contains("replacement session is unavailable")
        || lower.contains("selected account is unavailable")
        || lower.contains("original session preserved")
        || lower.contains("automatic resume cancelled")
        || lower.contains("unconfirmed replacement")
    {
        catalog::settings::HANDOFF_FAILED
    } else {
        return None;
    };
    Some(key.in_language(lang).to_owned())
}

pub fn sanitize_handoff_error_in(raw: &str, lang: Language) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(handoff) = try_sanitize_handoff_error_in(trimmed, lang) {
        return handoff;
    }
    if let Some(notice) = translate_daemon_notice_in(trimmed, lang) {
        return notice;
    }
    if let Some(key) = find_catalog_message(trimmed) {
        return key.in_language(lang).to_owned();
    }
    if has_internal_diagnostic_marker(trimmed) {
        return catalog::settings::HANDOFF_FAILED
            .in_language(lang)
            .to_owned();
    }
    trimmed.to_owned()
}

pub fn sanitize_handoff_error(raw: &str) -> String {
    sanitize_handoff_error_in(raw, language())
}

fn cached_notice_line_in(value: &str, lang: Language) -> String {
    let trimmed = value.trim();
    if let Some(notice) = translate_daemon_notice_in(trimmed, lang) {
        return notice;
    }
    if let Some(handoff) = try_sanitize_handoff_error_in(trimmed, lang) {
        return handoff;
    }
    if let Some(key) = find_catalog_message(trimmed) {
        return key.in_language(lang).to_owned();
    }
    if let Some((label, detail)) = trimmed.split_once(": ")
        && let Some(app) = label
            .strip_suffix(" 열기 실패")
            .or_else(|| label.strip_prefix("Failed to open "))
    {
        let clean_detail = translate_daemon_notice_in(detail, lang)
            .or_else(|| {
                has_internal_diagnostic_marker(detail)
                    .then(|| catalog::settings::IO_GENERIC.in_language(lang).to_owned())
            })
            .unwrap_or_else(|| detail.to_owned());
        return catalog::open_in::FAILED.format_in(lang, &[("app", app), ("error", &clean_detail)]);
    }
    let parts = trimmed
        .split_once(": ")
        .map(|(label, detail)| (label, detail, ": "))
        .into_iter()
        // 데몬 알림의 "<이유> — <상태>". 이유 안에도 줄표가 있을 수 있어 마지막에서 나눈다.
        .chain(
            trimmed
                .rsplit_once(" — ")
                .map(|(label, detail)| (label, detail, " — ")),
        );
    for (label, detail, separator) in parts {
        let label_msg = translate_daemon_notice_in(label, lang)
            .or_else(|| find_catalog_message(label).map(|k| k.in_language(lang).to_owned()));
        let detail_msg = translate_daemon_notice_in(detail, lang)
            .or_else(|| find_catalog_message(detail).map(|k| k.in_language(lang).to_owned()));
        if label_msg.is_some() || detail_msg.is_some() {
            if separator == " — " && is_last_value_suffix(detail) {
                return format!(
                    "{} ({})",
                    label_msg.as_deref().unwrap_or(label),
                    catalog::daemon_notice::USAGE_LAST_VALUE.in_language(lang),
                );
            }
            return format!(
                "{}{separator}{}",
                label_msg.as_deref().unwrap_or(label),
                detail_msg.as_deref().unwrap_or(detail),
            );
        }
    }
    if has_internal_diagnostic_marker(trimmed) {
        let fallback = if is_account_or_usage_error(&trimmed.to_ascii_lowercase(), trimmed) {
            catalog::settings::ACCOUNTS_ACTION_FAILED
        } else {
            catalog::settings::IO_GENERIC
        };
        return fallback.in_language(lang).to_owned();
    }
    trimmed.to_owned()
}

pub fn cached_notice_in(value: &str, lang: Language) -> String {
    if !value.contains('\n') {
        return cached_notice_line_in(value, lang);
    }
    value
        .split('\n')
        .map(|line| cached_notice_line_in(line, lang))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Resolve an app-owned cached notice again after a language change. Only complete
/// messages or catalog labels/details around `: ` are translated; error details and input
/// previews are copied verbatim. Do not use this for terminal output or user-authored content.
pub fn cached_notice(value: &str) -> String {
    cached_notice_in(value, language())
}

/// 설정 검색 색인(OWE-656) — 한·영·중 키워드는 UI 문구라 카탈로그에 둔다. 사용처: `settings/search.rs`.
pub const SETTINGS_SEARCH_INDEX: &[(crate::admin_tab::AdminTab, Message, &[&str])] = &[
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::LANGUAGE,
        &[
            "한국어",
            "영어",
            "중국어",
            "korean",
            "english",
            "chinese",
            "中文",
            "简体中文",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::THEME,
        &["다크", "라이트", "외관", "dark", "light", "appearance"],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::ZOOM,
        &["확대", "축소", "크기", "scale"],
    ),
    (
        crate::admin_tab::AdminTab::Plugins,
        catalog::settings::PLUGINS_MASTER_TITLE,
        &[
            "플러그인",
            "커뮤니티",
            "테마",
            "번역",
            "언어팩",
            "단축키",
            "plugin",
            "plugins",
            "extension",
            "extensions",
            "language pack",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::TERMINAL_FONT,
        &[
            "글꼴",
            "폰트",
            "서체",
            "고정폭",
            "font",
            "typeface",
            "monospace",
            "menlo",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::FONT_SIZE,
        &["글꼴", "폰트", "글자", "font", "text size"],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::TERMINAL_FONT_WEIGHT,
        &["굵기", "weight", "font weight"],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::TERMINAL_FONT_WEIGHT_BOLD,
        &["굵기", "굵은", "bold weight", "font weight"],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::TERMINAL_LINE_HEIGHT,
        &["줄 높이", "행간", "line height", "leading"],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::TERMINAL_CELL_WIDTH,
        &["칸 너비", "자간", "cell width", "letter spacing"],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::TERMINAL_SCROLL_SPEED,
        &["스크롤", "휠", "scroll speed", "wheel"],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::TERMINAL_FONT_LIGATURES,
        &["합자", "리가처", "ligature", "ligatures", "calt"],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::WINDOW_STYLE,
        &[
            "글래스",
            "글라스",
            "유리",
            "클래식",
            "단색",
            "창 스타일",
            "glass",
            "classic",
            "solid",
            "apple",
            "liquid",
            "vibrancy",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::WINDOW_BLUR,
        &["흐림", "블러", "blur", "vibrancy", "translucent"],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::UNFOCUSED_PANE_VEIL,
        &["가림막", "비활성", "veil", "dim", "unfocused pane"],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::REMOTE_PREDICTIVE_ECHO,
        &[
            "예측",
            "에코",
            "로컬 에코",
            "원격",
            "지연",
            "mosh",
            "predict",
            "predictive",
            "local echo",
            "latency",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::REMOTE_PREDICTIVE_ECHO_STYLE,
        &[
            "예측",
            "에코",
            "밑줄",
            "흐리게",
            "predict",
            "underline",
            "dim",
            "echo style",
        ],
    ),
    (
        crate::admin_tab::AdminTab::System,
        catalog::settings::NOTIFICATIONS,
        &[
            "배지", "dock", "badge", "notify", "입력", "input", "승인", "완료", "done", "벨",
            "bell",
        ],
    ),
    (
        crate::admin_tab::AdminTab::System,
        catalog::settings::ALERT_SOUND,
        &["소리", "sound"],
    ),
    (
        crate::admin_tab::AdminTab::System,
        catalog::settings::KEEP_AWAKE,
        &["잠자기", "슬립", "sleep", "caffeinate"],
    ),
    (
        crate::admin_tab::AdminTab::System,
        catalog::settings::FILES_TITLE,
        &[
            "settings.toml",
            "커서",
            "cursor",
            "깜박임",
            "blink",
            "투명",
            "opacity",
            "옵션",
            "option",
            "meta",
            "복사",
            "copy",
            "에디터",
            "editor",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Updates,
        catalog::settings::UPDATES_TITLE,
        &[
            "업데이트",
            "버전",
            "릴리스",
            "변경 사항",
            "update",
            "version",
            "release",
            "what's new",
            "changelog",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Updates,
        catalog::settings::UPDATES_AUTO_RESTART,
        &["자동 재시작", "업데이트", "auto restart", "relaunch"],
    ),
    (
        crate::admin_tab::AdminTab::Accounts,
        catalog::settings::ACCOUNTS_SUBHEADER,
        &["로그인", "사용량", "login", "usage", "provider"],
    ),
    (
        crate::admin_tab::AdminTab::Agents,
        catalog::settings::DEFAULT_AGENT_TITLE,
        &[
            "claude",
            "codex",
            "agy",
            "antigravity",
            "cursor",
            "opencode",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Appearance,
        catalog::settings::DEFAULT_VIEW_MODE_TITLE,
        &[
            "채팅 ui",
            "chat ui",
            "기본 보기",
            "기본 모드",
            "화면 모드",
            "채팅",
            "터미널",
            "대화",
            "default mode",
            "view mode",
            "chat",
            "terminal",
            "hybrid chat",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Agents,
        catalog::settings::CHAT_AUTO_CONTINUE_TITLE,
        &[
            "자동 재개",
            "한도",
            "리셋",
            "auto continue",
            "rate limit",
            "reset",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Agents,
        catalog::settings::RESUME_WORK_ON_RESTART_TITLE,
        &[
            "재시작",
            "작업 재개",
            "워커 복구",
            "resume work",
            "restart",
            "worker recovery",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Agents,
        catalog::settings::PROMPT_CACHE_TIMER_TITLE,
        &[
            "캐시",
            "타이머",
            "프롬프트 캐시",
            "prompt cache",
            "cache timer",
            "ttl",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Agents,
        catalog::settings::BOT_QUEUE_FOLLOW_UPS_TITLE,
        &[
            "봇",
            "후속",
            "대기열",
            "즉시 반영",
            "queue follow-ups",
            "steer",
            "bot follow ups",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Agents,
        catalog::settings::YOLO_TITLE,
        &["권한", "자동 승인", "yolo", "permission"],
    ),
    (
        crate::admin_tab::AdminTab::Agents,
        catalog::settings::WORKSPACE_TRUST_PRESET,
        &[
            "신뢰",
            "프리셋",
            "워크스페이스",
            "trust",
            "preset",
            "workspace",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Agents,
        catalog::settings::AGENT_ARGS,
        &["인자", "args", "arguments"],
    ),
    (
        crate::admin_tab::AdminTab::Agents,
        catalog::settings::AGENT_ENV,
        &["환경변수", "env", "environment"],
    ),
    (
        crate::admin_tab::AdminTab::Agents,
        catalog::settings::AUTO_SETUP_ALL_TITLE,
        &[
            "자동 설정",
            "원클릭",
            "스킬",
            "훅",
            "auto setup",
            "one click",
            "skill",
            "hook",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Agents,
        catalog::settings::AGENT_HOOKS_TITLE,
        &["훅", "상태 감지", "hook", "status"],
    ),
    (
        crate::admin_tab::AdminTab::Machines,
        catalog::settings::TAB_REMOTE_KRILL,
        &[
            "초대",
            "페어링",
            "다른 컴퓨터",
            "원격 컴퓨터",
            "다른 기기",
            "접속 허용",
            "invite",
            "pair",
            "computer",
            "device",
            "p2p",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Machines,
        catalog::settings::SSH_TITLE,
        &[
            "원격",
            "호스트",
            "ssh",
            "remote",
            "host",
            "tailscale",
            "테일스케일",
            "머신",
            "machine",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Mobile,
        catalog::mobile::SHOW_MOBILE_BUTTON,
        &[
            "사이드바",
            "숨기기",
            "표시",
            "버튼",
            "바로가기",
            "모바일",
            "sidebar",
            "hide",
            "show",
            "button",
            "shortcut",
            "mobile",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Mobile,
        catalog::mobile::PAIR_SECTION,
        &[
            "스마트폰",
            "휴대폰",
            "모바일",
            "qr",
            "페어링",
            "phone",
            "mobile",
            "ios",
            "android",
            "pairing",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Mobile,
        catalog::mobile::PAGE_TAILSCALE,
        &["tailscale", "테일스케일", "vpn", "사설망"],
    ),
    (
        crate::admin_tab::AdminTab::Mobile,
        catalog::mobile::PAGE_TUNNEL,
        &["릴레이", "구글", "relay", "google", "tunnel", "터널"],
    ),
    (
        crate::admin_tab::AdminTab::Voice,
        catalog::settings::TAB_VOICE,
        &[
            "음성",
            "마이크",
            "받아쓰기",
            "pipito",
            "피피토",
            "voice",
            "dictation",
            "vocab",
            "단어장",
            "refine",
            "다듬기",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Project,
        catalog::settings::SCHEDULES_TITLE,
        &[
            "스케줄",
            "크론",
            "자동화",
            "precheck",
            "schedule",
            "cron",
            "isolate",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Project,
        catalog::settings::SYMLINKS_TITLE,
        &[
            "심볼릭 링크",
            "심링크",
            "워크트리",
            "symlink",
            "symlinks",
            ".env",
            "sharedDirectories",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Project,
        catalog::settings::HOOKS_TITLE,
        &[
            "훅",
            "스크립트",
            "아카이브",
            "setup",
            "archive",
            "hook",
            "orca.yaml",
        ],
    ),
    (
        crate::admin_tab::AdminTab::QuickCommands,
        catalog::settings::TAB_QUICK_COMMANDS,
        &[
            "빠른 명령",
            "단축 명령",
            "스니펫",
            "quick command",
            "quick commands",
            "snippet",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Shortcuts,
        catalog::settings::TAB_SHORTCUTS,
        &["단축키", "키 바인딩", "shortcut", "keybinding", "keys.toml"],
    ),
    (
        crate::admin_tab::AdminTab::System,
        catalog::settings::RESOURCES_TITLE,
        &["개인정보", "privacy"],
    ),
    (
        crate::admin_tab::AdminTab::System,
        catalog::settings::RECORDING_TITLE,
        &["기록", "히스토리", "history", "recording"],
    ),
    (
        crate::admin_tab::AdminTab::System,
        catalog::settings::ERROR_REPORTS_TITLE,
        &[
            "오류 보고",
            "크래시",
            "개인정보",
            "error reporting",
            "crash",
            "privacy",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Disk,
        catalog::settings::SPACE_TITLE,
        &[
            "용량",
            "디스크",
            "클린업",
            "워크트리",
            "space",
            "disk",
            "cleanup",
            "worktree cleanup",
            "target",
            "node_modules",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Disk,
        catalog::settings::CLEANUP_POLICY_KEEP_WHEN,
        &[
            "자동 정리",
            "로컬 파일",
            "보호",
            "keep when",
            "ignored files",
            "cleanup policy",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Disk,
        catalog::settings::CLEANUP_POLICY_MERGED,
        &["병합", "머지", "merged", "cleanup policy"],
    ),
    (
        crate::admin_tab::AdminTab::Disk,
        catalog::settings::CLEANUP_POLICY_UNCHANGED,
        &["변경 없는", "unchanged", "cleanup policy"],
    ),
    (
        crate::admin_tab::AdminTab::Disk,
        catalog::settings::CLEANUP_POLICY_INACTIVE,
        &["비활성", "보관", "inactive", "archive", "cleanup policy"],
    ),
    (
        crate::admin_tab::AdminTab::Disk,
        catalog::settings::CLEANUP_POLICY_WORKERS,
        &[
            "워커",
            "오케스트레이션",
            "orchestration workers",
            "cleanup policy",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Feedback,
        catalog::settings::TAB_FEEDBACK,
        &[
            "피드백",
            "의견",
            "버그",
            "제보",
            "문의",
            "feedback",
            "bug",
            "report",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Install,
        catalog::settings::INSTALL_ALIAS_TITLE,
        &[
            "에일리어스",
            "별칭",
            "단축 명령어",
            "yolo",
            "alias",
            "aliases",
        ],
    ),
    (
        crate::admin_tab::AdminTab::Install,
        catalog::settings::TAB_INSTALL,
        &[
            "설치",
            "원클릭",
            "프론티어",
            "노드",
            "깃",
            "브루",
            "install",
            "setup",
            "claude",
            "codex",
            "agy",
            "git",
            "node",
            "nodejs",
            "npm",
            "gh",
            "homebrew",
            "brew",
            "winget",
            "uv",
            "bun",
            "pnpm",
        ],
    ),
];

/// Formats a structured [`krill_proto::bots::BotSessionRefusal`] in Korean from the reader's
/// perspective, routing any embedded English `detail` through [`cached_notice_in`].
/// Simplified Chinese uses [`format_bot_refusal_zh`] and English `BotSessionRefusal::message_en`.
#[must_use]
pub fn format_bot_refusal_ko(
    refusal: &krill_proto::bots::BotSessionRefusal,
    host_name: Option<&str>,
) -> String {
    use krill_proto::bots::{BotRefusalCode, bot_agent_display_name};

    let agent = refusal
        .agent
        .as_deref()
        .map_or_else(|| "에이전트".to_owned(), bot_agent_display_name);
    let on_host = host_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|h| format!("{h}의 "))
        .unwrap_or_default();
    let on_host_loc = host_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|h| format!("{h}에 "))
        .unwrap_or_default();
    let detail_ko = refusal
        .detail
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|d| cached_notice_in(d, Language::Ko));
    match refusal.code {
        BotRefusalCode::CliTooOld => match (&refusal.installed_version, &refusal.minimum_version) {
            (Some(installed), Some(min)) => {
                format!(
                    "{on_host}{agent} CLI 버전이 {installed}입니다. 채팅을 시작하려면 {min} 이상이 필요합니다."
                )
            }
            (_, Some(min)) => {
                format!(
                    "{on_host}{agent} CLI가 너무 오래되었습니다. 채팅을 시작하려면 {min} 이상이 필요합니다."
                )
            }
            _ => format!("{on_host}{agent} CLI 버전이 채팅 지원 기준보다 오래되었습니다."),
        },
        BotRefusalCode::CliNotInstalled => {
            format!("{on_host_loc}{agent} CLI가 설치되어 있지 않습니다.")
        }
        BotRefusalCode::BotPaused => match refusal
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(name) => {
                format!("'{name}' 봇이 일시정지되었습니다. 재개한 뒤 채팅을 시작하세요.")
            }
            None => "봇이 일시정지되었습니다. 재개한 뒤 채팅을 시작하세요.".to_owned(),
        },
        BotRefusalCode::UnknownAgent => {
            format!("{on_host_loc}'{agent}' 에이전트를 사용할 수 없습니다.")
        }
        BotRefusalCode::InvalidLaunchConfig => match detail_ko {
            Some(detail) => format!("{agent} 채팅을 시작할 수 없습니다: {detail}"),
            None => format!("{agent} 실행 설정이 올바르지 않습니다."),
        },
        BotRefusalCode::HostUnsupported => match detail_ko {
            Some(detail) => detail,
            None => format!("{on_host_loc}채팅을 지원하지 않습니다."),
        },
        BotRefusalCode::AuthRequired => {
            format!("채팅을 시작하려면 {on_host_loc}{agent}에 로그인해야 합니다.")
        }
        BotRefusalCode::QuotaExceeded => match detail_ko {
            Some(detail) => format!("{agent} 사용량 한도에 도달했습니다: {detail}"),
            None => format!("{agent} 사용량 한도에 도달했습니다."),
        },
        BotRefusalCode::SpawnFailed => match detail_ko {
            Some(detail) => {
                format!("{on_host_loc}{agent} 채팅을 시작하지 못했습니다: {detail}")
            }
            None => format!("{on_host_loc}{agent} 채팅을 시작하지 못했습니다."),
        },
    }
}

/// Formats a structured bot refusal in the active language.
#[must_use]
pub fn format_bot_refusal(
    refusal: &krill_proto::bots::BotSessionRefusal,
    host_name: Option<&str>,
    language: Language,
) -> String {
    match language {
        Language::Ko => format_bot_refusal_ko(refusal, host_name),
        Language::En => refusal.message_en(host_name),
        Language::Zh => format_bot_refusal_zh(refusal, host_name),
    }
}

fn format_bot_refusal_zh(
    refusal: &krill_proto::bots::BotSessionRefusal,
    host_name: Option<&str>,
) -> String {
    use krill_proto::bots::{BotRefusalCode, bot_agent_display_name};

    let agent = refusal
        .agent
        .as_deref()
        .map_or_else(|| "智能体".to_owned(), bot_agent_display_name);
    let host = host_name.map(str::trim).filter(|name| !name.is_empty());
    // Modifier form ("Mac 上的") for CLI version and sign-in; adverbial form ("在 Mac 上")
    // for starting a chat or an unsupported host.
    let host_modifier = host.map_or(String::new(), |name| format!("{name}上的"));
    let at_host = host.map_or(String::new(), |name| format!("在{name}上"));
    let detail = refusal
        .detail
        .as_deref()
        .map(str::trim)
        .filter(|detail| !detail.is_empty())
        .map(|detail| cached_notice_in(detail, Language::Zh));
    match refusal.code {
        BotRefusalCode::CliTooOld => match (&refusal.installed_version, &refusal.minimum_version) {
            (Some(installed), Some(minimum)) => {
                format!(
                    "{host_modifier}{agent} CLI 版本为 {installed}，需要 {minimum} 或更高版本才能启动聊天。"
                )
            }
            (_, Some(minimum)) => {
                format!(
                    "{host_modifier}{agent} CLI 版本过旧，需要 {minimum} 或更高版本才能启动聊天。"
                )
            }
            _ => format!("{host_modifier}{agent} CLI 版本过旧，暂不支持聊天。"),
        },
        BotRefusalCode::CliNotInstalled => format!("{host_modifier}{agent} CLI 尚未安装。"),
        BotRefusalCode::BotPaused => match refusal
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            Some(name) => format!("机器人“{name}”已暂停，请先恢复后再开始聊天。"),
            None => "机器人已暂停，请先恢复后再开始聊天。".to_owned(),
        },
        BotRefusalCode::UnknownAgent => format!("{at_host}无法使用“{agent}”智能体。"),
        BotRefusalCode::InvalidLaunchConfig => detail.map_or_else(
            || format!("{agent} 聊天启动配置无效。"),
            |copy| format!("无法启动 {agent} 聊天：{copy}"),
        ),
        BotRefusalCode::HostUnsupported => {
            detail.unwrap_or_else(|| format!("{at_host}暂不支持聊天。"))
        }
        BotRefusalCode::AuthRequired => format!("开始聊天前，请先登录{host_modifier}{agent}。"),
        BotRefusalCode::QuotaExceeded => detail.map_or_else(
            || format!("{agent} 的使用额度已用完。"),
            |copy| format!("{agent} 的使用额度已用完：{copy}"),
        ),
        BotRefusalCode::SpawnFailed => detail.map_or_else(
            || format!("无法{at_host}启动 {agent} 聊天。"),
            |copy| format!("无法{at_host}启动 {agent} 聊天：{copy}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::catalog;

    /// UI/UX 다듬기 회귀: 새로 넣은 키가 에이전트명·개수를 치환한다.
    #[test]
    fn inserted_keys_format_their_args() {
        let handoff = catalog::shell::HANDOFF_SENT.format(&[("agent", "codex")]);
        assert!(handoff.contains("codex"), "{handoff}");
        let dirty = catalog::sidebar::DIRTY_COUNT.format(&[("n", "3")]);
        assert!(dirty.contains('3'), "{dirty}");
        assert!(!catalog::sidebar::EMPTY.get().is_empty());
    }

    /// OWE-899: 글꼴 폴백 경고가 지정값·대체값을 모두 밝힌다.
    #[test]
    fn terminal_font_fallback_names_both_fonts() {
        let msg = catalog::settings::TERMINAL_FONT_FALLBACK
            .format(&[("requested", "SF Mono"), ("effective", "Menlo")]);
        assert!(msg.contains("SF Mono"), "{msg}");
        assert!(msg.contains("Menlo"), "{msg}");
        assert!(
            catalog::settings::TERMINAL_FONT_FALLBACK
                .in_language(super::Language::En)
                .contains("{requested}")
        );
    }

    #[test]
    fn window_terminology_unified_to_chang() {
        use super::Language::Ko;
        assert_eq!(catalog::settings::SC_NEW_WINDOW.in_language(Ko), "새 창");
        assert_eq!(
            catalog::settings::SC_NEW_WINDOW.in_language(Ko),
            catalog::general::NEW_WINDOW.in_language(Ko)
        );
        assert_eq!(
            catalog::settings::SC_CLOSE_WINDOW.in_language(Ko),
            "창 닫기"
        );
        assert_eq!(
            catalog::settings::SC_CLOSE_WINDOW.in_language(Ko),
            catalog::general::CLOSE_WINDOW.in_language(Ko)
        );
        assert_eq!(catalog::general::WINDOW_MENU.in_language(Ko), "창");
        assert_eq!(catalog::settings::SC_CLOSE_PANE.in_language(Ko), "칸 닫기");
        for m in super::ALL.iter().chain(super::link_ui::ALL.iter()) {
            assert!(
                !m.in_language(Ko).contains("윈도우"),
                "{} still contains '윈도우': {}",
                m.id,
                m.in_language(Ko)
            );
        }
    }

    #[test]
    fn daemon_notice_and_handoff_sanitization_covers_ko_and_en() {
        use super::{
            Language::{En, Ko},
            cached_notice, cached_notice_in, sanitize_handoff_error, sanitize_handoff_error_in,
        };

        for lang in [Ko, En] {
            let msg_401 = cached_notice_in(
                "Usage API rejected the sign-in (HTTP 401). Check the account login",
                lang,
            );
            assert_eq!(
                msg_401,
                catalog::daemon_notice::USAGE_HTTP_401.in_language(lang)
            );
            assert!(!msg_401.contains("401") && !msg_401.contains("Usage API"));

            let msg_403 = cached_notice_in("Usage API denied access (HTTP 403)", lang);
            assert_eq!(
                msg_403,
                catalog::daemon_notice::USAGE_HTTP_403.in_language(lang)
            );
            assert_eq!(
                cached_notice_in("  usage API returned HTTP 403  ", lang),
                catalog::daemon_notice::USAGE_HTTP_403.in_language(lang)
            );

            let msg_500 = cached_notice_in("Usage API error (HTTP 500)", lang);
            assert_eq!(
                msg_500,
                catalog::daemon_notice::USAGE_INTERNAL.in_language(lang)
            );
            assert!(!msg_500.contains("500") && !msg_500.contains("HTTP"));

            let msg_429_last =
                cached_notice_in("Usage API rate limited (429) — last successful value", lang);
            assert_eq!(
                msg_429_last,
                format!(
                    "{} ({})",
                    catalog::daemon_notice::USAGE_RATE_LIMITED.in_language(lang),
                    catalog::daemon_notice::USAGE_LAST_VALUE.in_language(lang),
                )
            );
            assert!(!msg_429_last.contains('—') && !msg_429_last.contains("429"));

            let resume_err = sanitize_handoff_error_in(
                "Session 41205: could not resume with selected account (exit 1); original session preserved",
                lang,
            );
            assert_eq!(
                resume_err,
                catalog::settings::HANDOFF_PRESERVED.in_language(lang)
            );
            assert!(!resume_err.contains("41205"));
            assert_eq!(
                cached_notice_in(
                    "Session 41205: could not resume with selected account",
                    lang
                ),
                catalog::settings::HANDOFF_PRESERVED.in_language(lang)
            );

            let retained = sanitize_handoff_error_in("replacement 99 was retained", lang);
            assert_eq!(
                retained,
                catalog::settings::HANDOFF_RETAINED.in_language(lang)
            );
            assert!(!retained.contains("99"));

            let unavailable = sanitize_handoff_error_in(
                "Replacement session is unavailable; original session preserved",
                lang,
            );
            assert_eq!(
                unavailable,
                catalog::settings::HANDOFF_FAILED.in_language(lang)
            );

            let selected_unavail = sanitize_handoff_error_in(
                "Selected account is unavailable; original session preserved",
                lang,
            );
            assert_eq!(
                selected_unavail,
                catalog::settings::HANDOFF_FAILED.in_language(lang)
            );

            let retire = sanitize_handoff_error_in(
                "Could not retire original session (busy); original session preserved",
                lang,
            );
            assert_eq!(
                retire,
                catalog::settings::HANDOFF_PRESERVED.in_language(lang)
            );

            assert_eq!(
                cached_notice_in("Custom calm notice", lang),
                "Custom calm notice"
            );
        }

        // Also check active-language entry points do not leak raw diagnostics.
        assert!(!cached_notice("Usage API error (HTTP 500)").contains("HTTP"));
        assert!(!sanitize_handoff_error("Session 41205: could not resume").contains("41205"));
    }
}

/// 기기 페어링 화면(MK-133b, OWE-669) 다국어 문구 카탈로그.
/// 비개발자용 문구 원칙에 따라 IP·포트·SSH·키 같은 기술 용어를 쓰지 않는다.
pub mod link_ui {
    use super::Message;

    macro_rules! link_ui_catalog {
        ($($key:ident => $values:tt),* $(,)?) => {
            $(pub const $key: Message = Message {
                id: concat!("link_ui.", stringify!($key)),
                ko: link_ui_catalog!(@ko $values),
                en: link_ui_catalog!(@en $values),
                zh: link_ui_catalog!(@zh $values),
            };)*
            pub const ALL: &[Message] = &[$($key),*];
        };
        (@ko ($ko:expr, $en:expr)) => { $ko };
        (@ko ($ko:expr, $en:expr, $zh:expr)) => { $ko };
        (@en ($ko:expr, $en:expr)) => { $en };
        (@en ($ko:expr, $en:expr, $zh:expr)) => { $en };
        (@zh ($ko:expr, $en:expr)) => { None };
        (@zh ($ko:expr, $en:expr, $zh:expr)) => { Some($zh) };
    }

    link_ui_catalog! {
        SERVER_TITLE => ("이 컴퓨터에 다른 기기 접속 허용", "Allow other devices to connect to this computer", "允许其他设备连接此电脑"),
        SERVER_DESC_ON => ("켜져 있습니다. 초대한 내 다른 컴퓨터에서만 이 컴퓨터의 작업 화면에 연결할 수 있습니다.", "Enabled. Only other computers you invite can connect to this computer.", "已启用。只有你邀请的其他电脑才能连接此电脑。"),
        SERVER_DESC_OFF => ("이 컴퓨터로 들어오는 연결을 허용하지 않습니다. 다른 컴퓨터에 연결하는 기능은 계속 사용할 수 있습니다.", "When off, incoming access is disabled. You can still connect to other computers.", "关闭时，将禁止其他设备访问此电脑。你仍可连接到其他电脑。"),
        SERVER_OFF_NOTICE => ("현재 접속 허용이 꺼져 있습니다. 초대하려면 스위치를 켜 주세요.", "Incoming access is off. Turn it on to create an invite.", "外部访问已关闭。请先开启后再创建邀请。"),
        TOGGLE_ON => ("켜짐", "On", "开启"),
        TOGGLE_OFF => ("꺼짐", "Off", "关闭"),
        ENABLE_BUTTON => ("켜기", "Turn on", "开启"),
        DISABLE_BUTTON => ("끄기", "Turn off", "关闭"),
        CREATE_INVITE => ("초대 링크 만들기", "Create invite link", "创建邀请链接"),
        RECREATE_INVITE => ("새로 만들기", "Create new link", "创建新链接"),
        INVITE_HEADING => ("1회용 초대 링크", "One-time invite link", "一次性邀请链接"),
        INVITE_GUIDE => ("아래 링크를 복사하거나 QR 코드를 다른 컴퓨터에서 스캔해 연결하세요.", "Copy the link below or scan the QR code from your other computer to connect.", "复制下方链接，或在另一台电脑上扫描二维码以连接。"),
        COPY_LINK => ("링크 복사", "Copy link", "复制链接"),
        COPIED_LINK => ("복사됨", "Copied", "已复制"),
        EXPIRES_IN_MS => ("남은 유효 시간: {m}분 {s}초", "Expires in {m}m {s}s", "将在 {m} 分 {s} 秒后过期"),
        EXPIRES_IN_S => ("남은 유효 시간: {s}초", "Expires in {s}s", "将在 {s} 秒后过期"),
        INVITE_EXPIRED => ("초대 링크의 유효 시간이 지났습니다. 새로 만들어 주세요.", "This invite link has expired. Please create a new one.", "此邀请链接已过期。请创建新链接。"),
        DEVICES_TITLE => ("이 컴퓨터에 접근 가능한 기기", "Devices allowed to access this computer", "允许访问此电脑的设备"),
        HUB_SUMMARY_ON => ("허용 중, 기기 {count}대", "Allowed, {count} devices", "已允许，{count} 台设备"),
        HUB_SUMMARY_OFF => ("꺼짐, 들어오는 연결 없음", "Off, no incoming connections", "已关闭，无外部连接"),
        ROUTE_SUMMARY => ("초대 링크로 연결", "Connected via invite link", "已通过邀请链接连接"),
        REMOTE_DISCONNECT_DETAIL => ("이 컴퓨터의 연결 목록에서 제거합니다. 원격 세션은 계속 실행되며, 다시 연결하려면 초대 링크가 필요합니다.", "Remove this connection from this computer. Remote sessions keep running. An invite link is needed to reconnect.", "从此电脑移除此连接。远程会话会继续运行；重新连接需要邀请链接。"),
        DEVICES_EMPTY => ("이 컴퓨터에 접근을 허용한 기기가 없습니다. 위의 초대 링크로 다른 컴퓨터를 연결하면 여기에 표시됩니다.", "No devices are allowed to access this computer yet. Share an invite link above to allow one.", "尚无设备获准访问此电脑。请在上方分享邀请链接，以允许一台设备访问。"),
        DEVICE_META => ("추가: {added} · 마지막 접속: {last_seen}", "Added: {added} · Last seen: {last_seen}", "添加时间：{added} · 上次在线：{last_seen}"),
        TIME_JUST_NOW => ("방금 전", "Just now", "刚刚"),
        TIME_MINUTES_AGO => ("{m}분 전", "{m}m ago", "{m} 分钟前"),
        TIME_HOURS_AGO => ("{h}시간 전", "{h}h ago", "{h} 小时前"),
        TIME_DAYS_AGO => ("{d}일 전", "{d}d ago", "{d} 天前"),
        LAST_SEEN_NEVER => ("접속 기록 제공 안 됨", "History unavailable", "历史记录不可用"),
        REVOKE_BUTTON => ("연결 끊기", "Disconnect", "断开连接"),
        RENAME_HOST_BUTTON => ("이름 바꾸기", "Rename", "重命名"),
        UPDATE_HOST_BUTTON => ("업데이트", "Update", "更新"),
        UPDATE_HOST_STARTED => ("업데이트를 요청했습니다. 상대 컴퓨터의 Krill이 새 버전으로 다시 시작됩니다.", "Update requested. Krill on the other computer will restart on the new version.", "已请求更新。另一台电脑上的 Krill 将重启并运行新版本。"),
        RENAME_HOST_SAVE => ("저장", "Save", "保存"),
        RENAME_HOST_CANCEL => ("취소", "Cancel", "取消"),
        REVOKE_CONFIRM_TITLE => ("'{name}' 기기의 연결을 끊을까요?", "Disconnect '{name}'?", "断开“{name}”的连接？"),
        REVOKE_CONFIRM_DETAIL => ("연결을 끊으면 이 기기에서는 더 이상 이 컴퓨터의 작업 화면을 볼 수 없습니다. 다시 연결하려면 새 초대 링크가 필요합니다.", "Once disconnected, this device can no longer view sessions on this computer. A new invite link will be required to reconnect.", "断开后，此设备将无法再查看此电脑上的会话。重新连接需要新的邀请链接。"),
        REVOKE_CONFIRM_YES => ("연결 끊기", "Disconnect", "断开连接"),
        REVOKE_CONFIRM_AGAIN => ("다시 눌러 연결 끊기", "Click again to disconnect", "再次点击即可断开连接"),
        REVOKE_CONFIRM_CANCEL => ("취소", "Cancel", "取消"),
        CLIENT_TITLE => ("다른 컴퓨터 추가", "Add another computer", "添加另一台电脑"),
        CLIENT_DESC => ("다른 컴퓨터에서 만든 초대 링크를 붙여넣어 연결하세요.", "Paste an invite link created on another computer to connect.", "粘贴在另一台电脑上创建的邀请链接以连接。"),
        PAIRING_TITLE => ("다른 컴퓨터 연결", "Connect another computer", "连接另一台电脑"),
        CLIENT_CLEAR => ("지우기", "Clear", "清除"),
        LINK_LABEL => ("초대 링크", "Invite link", "邀请链接"),
        LINK_PLACEHOLDER => ("krill://pair?... 링크를 붙여넣으세요", "Paste krill://pair?... link here", "在此粘贴 krill://pair?... 链接"),
        PASTE_BUTTON => ("붙여넣기", "Paste", "粘贴"),
        CLIPBOARD_FOUND => ("클립보드에 초대 링크가 있습니다", "Invite link found in clipboard", "在剪贴板中找到邀请链接"),
        CLIPBOARD_AUTO_FILL => ("클립보드 링크 자동 채움", "Fill from clipboard", "从剪贴板填充"),
        HOST_NAME_LABEL => ("연결할 컴퓨터 이름 (이 컴퓨터에서 보일 이름)", "Name for the other computer (shown on this computer)", "另一台电脑的名称（将显示在此电脑上）"),
        HOST_NAME_PLACEHOLDER => ("비워 두면 상대 컴퓨터가 알려준 이름을 씁니다", "Leave empty to use the other computer’s own name", "留空则使用另一台电脑自己的名称"),
        DEVICE_NAME_LABEL => ("이 컴퓨터 이름 (상대 컴퓨터에서 보일 이름)", "This computer’s name (shown on the other computer)", "此电脑的名称（将显示在另一台电脑上）"),
        DEVICE_NAME_PLACEHOLDER => ("예: 내 노트북", "e.g. My laptop", "例如：我的笔记本电脑"),
        DEFAULT_DEVICE_NAME => ("내 컴퓨터", "My computer", "我的电脑"),
        USER_MAC_NAME => ("{user}의 컴퓨터", "{user}’s computer", "{user} 的电脑"),
        CONNECT_BUTTON => ("연결", "Connect", "连接"),
        CLOSE_BUTTON => ("닫기", "Close", "关闭"),
        STATUS_CONNECTING => ("연결 중… 상대 컴퓨터와 페어링을 진행하고 있습니다.", "Connecting… Pairing with the other computer.", "正在连接…正在与另一台电脑配对。"),
        STATUS_PAIRED => ("페어링 완료! '{name}' 기기와 연결되었습니다.", "Pairing complete! Connected to '{name}'.", "配对完成！已连接到“{name}”。"),
        STATUS_FAILED_PREFIX => ("연결 실패: {reason}", "Connection failed: {reason}", "连接失败：{reason}"),
        ERR_EXPIRED_LINK => ("만료된 링크입니다. 상대 컴퓨터에서 초대 링크를 새로 만들어 다시 시도해 주세요.", "This invite link has expired. Create a new link on the other computer and try again.", "此邀请链接已过期。请在另一台电脑上创建新链接并重试。"),
        ERR_ALREADY_USED_LINK => ("이미 쓴 링크입니다. 초대 링크는 한 번만 사용할 수 있으니 새로 만들어 주세요.", "This invite link was already used. Each link works once; please create a new one.", "此邀请链接已被使用。每个链接只能使用一次，请创建新链接。"),
        ERR_REMOTE_MAC_OFFLINE => ("상대 컴퓨터가 꺼져 있거나 접속 허용이 꺼져 있습니다. 상대 컴퓨터를 확인한 뒤 다시 시도해 주세요.", "The other computer is turned off or has remote access disabled. Check the other computer and try again.", "另一台电脑已关机或已禁用远程访问。请检查另一台电脑并重试。"),
        ERR_NO_INTERNET => ("인터넷 연결이 없습니다. Wi-Fi나 네트워크 상태를 확인한 뒤 다시 시도해 주세요.", "No internet connection. Check your Wi-Fi or network connection and try again.", "没有互联网连接。请检查 Wi-Fi 或网络连接后重试。"),
        ERR_SERVER_CHANGE => ("접속 허용 설정을 바꾸지 못했습니다. 잠시 후 다시 시도해 주세요.", "Could not change access settings. Please try again.", "无法更改访问设置。请重试。"),
        ERR_SERVER_NOT_READY => ("이 컴퓨터의 접속 허용을 켜고 준비가 끝난 뒤 초대 링크를 만들어 주세요.", "Turn on access to this computer and wait until it is ready before creating an invite.", "请先开启此电脑的访问权限，等待其就绪后再创建邀请。"),
        ERR_UNAVAILABLE => ("연결을 완료하지 못했습니다. 상대 컴퓨터와 네트워크를 확인한 뒤 다시 시도해 주세요.", "Could not connect. Check the other computer and your network, then try again.", "无法连接。请检查另一台电脑和网络后重试。"),
        ERR_UPDATE => ("원격 컴퓨터를 업데이트하지 못했습니다. 상대 컴퓨터에 Krill이 설치돼 있는지 확인해 주세요.", "Could not update the remote computer. Check that Krill is installed there.", "无法更新远程电脑。请确认那里已安装 Krill。"),
        ERR_UPDATE_UNSUPPORTED => ("상대 컴퓨터의 Krill이 원격 업데이트를 지원하지 않습니다. 그 컴퓨터에서 직접 업데이트해 주세요.", "Krill on the other computer does not support remote updates. Update it there directly.", "另一台电脑上的 Krill 不支持远程更新。请直接在那台电脑上更新。"),
        ERR_DISCONNECT => ("연결을 해제하지 못했습니다. 잠시 후 다시 시도해 주세요.", "Could not disconnect. Please try again.", "无法断开连接。请重试。"),
        ERR_RATE_LIMITED => ("시도가 너무 많습니다. 잠시 기다린 뒤 다시 연결해 주세요.", "Too many attempts. Wait a moment and try again.", "尝试次数过多。请稍候再试。"),
        ERR_QR => ("QR 코드를 만들지 못했습니다. 초대 링크를 새로 만들어 주세요.", "Could not create the QR code. Please create a new invite.", "无法生成二维码。请创建新的邀请。"),
        ERR_REVOKED => ("이 컴퓨터의 접속 권한이 해제됐습니다. 다시 초대받아 주세요.", "This computer’s access has been revoked. Please ask for a new invite.", "此电脑的访问权限已被撤销。请请求新的邀请。"),
        ROUTE_DIRECT => ("직접 연결", "Direct", "直连"),
        ROUTE_RELAY => ("중계 연결", "Relay", "中继"),
        RTT => ("응답 {ms}ms", "RTT {ms}ms", "RTT {ms} ms"),
        ERR_INVALID_LINK => ("올바른 초대 링크 형식이 아닙니다. 상대 컴퓨터에서 복사한 초대 링크(krill://pair?...)를 붙여넣어 주세요.", "Not a valid invite link. Paste the krill://pair?... link copied from the other computer.", "邀请链接无效。请粘贴从另一台电脑复制的 krill://pair?... 链接。"),
        NEARBY_TITLE => ("근처 컴퓨터 (같은 Wi-Fi)", "Nearby computers (Same Wi-Fi)", "附近的电脑（同一 Wi-Fi）"),
        NEARBY_REFRESH => ("다시 찾기", "Refresh", "刷新"),
        NEARBY_EMPTY => ("근처 컴퓨터 자동 찾기는 아직 지원하지 않습니다. 초대 링크로 연결해 주세요.", "Nearby discovery is not available yet. Please use an invite link.", "附近发现功能尚不可用。请使用邀请链接。"),
        NEARBY_SELECT => ("선택", "Select", "选择"),
        NEARBY_CONNECT => ("연결", "Connect", "连接"),
        DEMO_DEVICE_AIR => ("내 노트북", "My laptop", "我的笔记本电脑"),
        DEMO_DEVICE_STUDIO => ("작업실 데스크톱", "Studio desktop", "工作室台式电脑"),
        DEMO_NEARBY_HOME => ("집 컴퓨터", "Home computer", "家中电脑"),
        DEMO_NEARBY_IMAC => ("거실 컴퓨터", "Living Room computer", "客厅电脑"),
    }
}

/// Orca `#47241`: localized copy for all 24 built-in bot templates (Korean from commit `510b0f63`,
/// Simplified Chinese imported from Orca `zh.json`, commit 83934625425e).
#[derive(Debug, Clone, Copy)]
pub struct BotTemplateLocalized {
    pub name: &'static str,
    pub description: &'static str,
    pub first_chat: &'static str,
    pub watches: &'static str,
    pub does: &'static str,
    pub reports: &'static str,
    pub needs_setup: Option<&'static str>,
    pub examples: [&'static str; 2],
}

#[expect(
    clippy::too_many_lines,
    reason = "static Korean localization table for all 24 built-in bot templates"
)]
#[must_use]
pub fn bot_template_ko(id: &str) -> Option<BotTemplateLocalized> {
    Some(match id {
        "pr-review" => BotTemplateLocalized {
            name: "PR 리뷰",
            description: "리뷰를 요청받은 PR을 살펴보고 위험한 변경을 정리합니다.",
            first_chat: "어떤 저장소를 볼지 물어본 뒤, 내 리뷰를 기다리는 열린 PR을 리뷰하고 결과를 파일과 줄 번호와 함께 이 채팅에 올립니다. 허락하기 전에는 GitHub에 댓글을 달지 않습니다.",
            watches: "선택한 저장소에서 내 리뷰를 기다리는 PR",
            does: "PR을 하나씩 검토해 위험한 변경과 빠진 테스트를 파일과 줄 번호와 함께 정리합니다.",
            reports: "이 채팅에서, 리뷰가 요청될 때",
            needs_setup: None,
            examples: [
                "#4121: 재시도 카운터가 초기화되지 않아 두 번째 장애부터는 재시도가 멈춥니다.",
                "새 타임아웃 경로를 다루는 테스트가 없습니다.",
            ],
        },
        "bug-investigation" => BotTemplateLocalized {
            name: "버그 조사",
            description: "제보된 버그를 재현하고 원인 위치를 찾습니다.",
            first_chat: "버그 리포트나 이슈 링크를 건네 주세요. 새 워크스페이스에서 에이전트를 시작해 재현 방법을 기록한 뒤 원인을 보고합니다. 수정은 동의한 뒤에만 작성합니다.",
            watches: "건네 주신 버그 리포트와 내게 할당된 Linear 이슈",
            does: "새 워크스페이스에서 버그를 재현하고, 시작 지점을 찾아 수정안을 제안합니다.",
            reports: "이 채팅에서, 재현과 원인을 찾았을 때",
            needs_setup: None,
            examples: [
                "Windows에서 KRL-640을 재현했습니다. 줄바꿈 없이 끝나는 텍스트를 붙여넣으면 마지막 줄이 사라집니다.",
                "원인: 붙여넣기 종료 마커가 마지막 청크보다 먼저 전송됩니다. 수정을 시작할까요?",
            ],
        },
        "dependency-updates" => BotTemplateLocalized {
            name: "의존성 업데이트",
            description: "오래되었거나 취약한 패키지를 확인하고 업그레이드를 제안합니다.",
            first_chat: "선택한 저장소의 오래되었거나 취약한 패키지를 긴급한 순서대로 정리합니다. 동의하면 에이전트가 그룹별로 PR을 하나씩 엽니다.",
            watches: "선택한 저장소의 패키지",
            does: "보안 권고와 오래된 패키지를 긴급한 순서로 정리하고, 동의하면 그룹별로 PR 하나씩 업그레이드합니다.",
            reports: "이 채팅에서, 매주 월요일 오전 9시",
            needs_setup: None,
            examples: [
                "권고 1건: http-client 6.19에 심각도 높음 취약점이 있으며 6.21에서 수정되었습니다.",
                "마이너 업그레이드 4건은 PR 하나로 묶어 올릴 수 있습니다.",
            ],
        },
        "unreviewed-work" => BotTemplateLocalized {
            name: "검토 안 된 에이전트 작업",
            description: "아직 아무도 보지 않은 에이전트 작업 결과를 매일 정리한 목록입니다.",
            first_chat: "에이전트가 변경을 마쳤지만 검토하지 않았거나 PR로 만들지 않은 워크스페이스를 정리합니다. 에이전트가 내 응답을 기다릴 때는 Krill이 이미 알려 주므로, 이 봇은 이미 끝난 작업을 다룹니다.",
            watches: "내 Krill 워크스페이스",
            does: "에이전트가 변경을 마쳤지만 아무도 검토하지 않았거나 PR을 열지 않은 워크스페이스를 정리합니다.",
            reports: "이 채팅에서, 평일 오전 9시",
            needs_setup: None,
            examples: [
                "mobile-pairing이 어제 340줄 변경으로 끝났고 PR이 없습니다.",
                "이번 주에 2건이 더 완료되었습니다.",
            ],
        },
        "workspace-cleanup" => BotTemplateLocalized {
            name: "워크스페이스 정리",
            description: "완료되었거나 방치된 워크스페이스를 찾아 삭제를 제안합니다.",
            first_chat: "PR이 병합되었거나 2주 동안 변경이 없는 워크스페이스를 커밋되지 않은 변경과 함께 정리합니다. 선택한 항목만 삭제합니다.",
            watches: "내 Krill 워크스페이스와 PR",
            does: "완료되었거나 방치된 워크스페이스를 커밋되지 않은 변경과 함께 정리하고, 선택한 항목만 삭제합니다.",
            reports: "이 채팅에서, 매주 금요일 오후 4시",
            needs_setup: None,
            examples: [
                "워크스페이스 6개가 완료되었습니다. 이번 주에 PR이 병합되었습니다.",
                "폴더 2개가 10월 20일 이후 변경이 없습니다.",
            ],
        },
        "security-check" => BotTemplateLocalized {
            name: "보안 점검",
            description: "병합된 변경에서 유출된 시크릿과 위험한 코드를 찾습니다.",
            first_chat: "선택한 저장소에서 지난주에 병합된 PR을 검토하고, 다시 살펴볼 항목을 파일과 줄 번호와 함께 정리합니다.",
            watches: "선택한 저장소에서 병합된 PR",
            does: "시크릿 유출, 인젝션, 인증 누락, 안전하지 않은 기본값을 점검합니다.",
            reports: "이 채팅에서, 매주 월요일 오전 9시와 PR이 병합될 때",
            needs_setup: None,
            examples: [
                "#4133이 인증 토큰을 포함한 요청 헤더 전체를 로그로 남깁니다.",
                "이번 주에는 그 외 항목이 없습니다.",
            ],
        },
        "release" => BotTemplateLocalized {
            name: "릴리스 준비 상태",
            description: "다음 릴리스를 막는 요소를 추적합니다.",
            first_chat: "실패한 체크, 리뷰 대기 중인 PR, 열린 블로커를 담은 짧은 준비 상태 목록을 유지합니다.",
            watches: "PR, 체크, 워크스페이스",
            does: "실패한 체크, 리뷰 대기 중인 PR, 열린 블로커를 담은 짧은 준비 상태 목록을 유지합니다.",
            reports: "이 채팅에서, 평일 아침",
            needs_setup: None,
            examples: [
                "1.5는 체크 1건 실패로 막혀 있습니다. #4121의 typecheck입니다.",
                "아직 리뷰가 필요한 PR이 2건 있습니다: #4108, #4130.",
            ],
        },
        "release-notes" => BotTemplateLocalized {
            name: "릴리스 노트",
            description: "병합된 PR로 다음 릴리스 노트 초안을 작성합니다.",
            first_chat: "마지막 릴리스 태그를 찾아 신규, 수정, 변경 세 그룹으로 노트 초안을 작성합니다. 편집은 이 채팅에서 하면 됩니다.",
            watches: "마지막 릴리스 이후 병합된 PR",
            does: "사용자용 릴리스 노트 초안을 신규, 수정, 변경 세 그룹으로 작성합니다.",
            reports: "이 채팅에서, 요청할 때",
            needs_setup: None,
            examples: [
                "1.5 초안: 신규 4건, 수정 9건, 변경 2건.",
                "가장 큰 변경: 봇끼리 스킬을 공유할 수 있습니다.",
            ],
        },
        "ci-failures" => BotTemplateLocalized {
            name: "CI 실패",
            description: "실패한 체크를 설명하고 불안정한 체크 목록을 관리합니다.",
            first_chat: "최근 2주간의 체크 실행 기록을 읽어 불안정한 체크를 정리한 뒤, 내 열린 PR에서 실패한 체크를 하나씩 설명합니다. 수정은 동의한 뒤에만 시작합니다.",
            watches: "선택한 저장소의 체크 실행 기록",
            does: "불안정한 체크와 진짜 실패를 구분하고, 실패마다 원인을 설명하며, 불안정한 체크 목록을 관리합니다.",
            reports: "이 채팅에서, 매주 월요일 오전 9시와 체크가 실패할 때",
            needs_setup: Some(
                "GitHub는 아직 브랜치별로 실패를 필터링할 수 없어, 봇이 저장소의 모든 실패를 보고 중요하지 않은 것은 건너뜁니다. 실패마다 턴이 한 번씩 사용됩니다.",
            ),
            examples: [
                "#4130 typecheck: export 이름이 바뀌었는데 호출 위치 2곳이 빠졌습니다. 수정은 커밋 1개입니다.",
                "이번 주 가장 불안정한 항목: 터미널 크기 조절 테스트, 30회 중 4회 실패.",
            ],
        },
        "deploy-watch" => BotTemplateLocalized {
            name: "배포 모니터링",
            description: "배포마다 바뀐 내용을 올리고 실패한 배포를 알려 줍니다.",
            first_chat: "배포 도구가 호출할 자동화 주소를 알려 주고, 배포된 PR을 바탕으로 배포마다 요약합니다.",
            watches: "배포 도구의 호출",
            does: "배포된 PR을 바탕으로 배포마다 요약하고 실패한 배포를 알려 줍니다.",
            reports: "이 채팅에서, 배포가 끝날 때마다",
            needs_setup: Some(
                "배포 도구 커넥터가 없어, 자동화 주소를 배포 도구에 직접 추가해야 합니다.",
            ),
            examples: [
                "운영 배포 14:02: PR 5건, 릴레이 재시도 수정 포함.",
                "스테이징 배포가 migrate 단계에서 실패했습니다: 컬럼이 이미 존재합니다.",
            ],
        },
        "support" => BotTemplateLocalized {
            name: "지원 분류",
            description: "아무도 답하지 않은 질문 목록을 관리합니다.",
            first_chat: "선택한 Slack 채널에서 답변이 없는 질문을 링크와 함께 정리하고, 이미 이슈가 있는 질문을 표시합니다.",
            watches: "선택한 Slack 채널",
            does: "답변이 없는 질문을 링크와 함께 정리하고, 이미 Linear 이슈가 있는 질문을 표시합니다.",
            reports: "이 채팅에서, 평일 2시간마다",
            needs_setup: None,
            examples: [
                "오전 11시 이후 #help에 새 질문 3건. 가장 오래된 질문: SSH 원격 연결이 계속 끊김, 2시간 경과.",
                "\"봇을 내보낼 수 있나요?\"는 이미 SUP-212가 있습니다.",
            ],
        },
        "feedback" => BotTemplateLocalized {
            name: "피드백 요약",
            description: "피드백을 주간 주제 목록으로 정리합니다.",
            first_chat: "선택한 채널의 최근 한 달 피드백을 주제별로 묶어 개수와 인용문을 함께 정리합니다.",
            watches: "Slack 피드백 채널",
            does: "피드백을 주제별로 묶어 인용문과 개수를 정리하고, 이미 있는 Linear 이슈를 연결합니다.",
            reports: "이 채팅에서, 매주 월요일 오전 9시",
            needs_setup: None,
            examples: [
                "가장 많은 주제: Windows 터미널에서 붙여넣기, 7명, KRL-640 연결됨.",
                "이번 주 새 요청: 3명이 봇 내보내기를 요청했습니다.",
            ],
        },
        "bug-intake" => BotTemplateLocalized {
            name: "버그 리포트 접수",
            description: "Slack의 버그 리포트를 재현 단계가 담긴 추적 가능한 이슈로 바꿉니다.",
            first_chat: "선택한 채널을 읽고 새 버그 리포트마다 이슈 초안을 작성합니다. 승인한 뒤에만 등록합니다.",
            watches: "버그가 제보되는 Slack 채널",
            does: "버그 리포트마다 재현 단계가 담긴 Linear 이슈 초안을 작성하고, 승인하면 등록합니다.",
            reports: "이 채팅에서, 버그가 제보될 때",
            needs_setup: None,
            examples: [
                "초안 작성: \"macOS 27에서 절전 후 터미널이 멈춤\", 재현 단계는 스레드에서 가져왔습니다.",
                "KRL-702와 중복일 수 있습니다.",
            ],
        },
        "issue-triage" => BotTemplateLocalized {
            name: "GitHub 이슈 분류",
            description: "새 이슈에 라벨을 붙이고, 중복을 찾고, 빠진 정보를 요청합니다.",
            first_chat: "선택한 저장소의 지난주 새 이슈를 훑어보고 라벨과 중복 후보를 이 채팅에 제안합니다.",
            watches: "선택한 저장소의 새 이슈",
            does: "새 이슈마다 라벨과 중복 후보를 제안하고 빠진 정보를 정리합니다.",
            reports: "이 채팅에서, 이슈가 열릴 때",
            needs_setup: None,
            examples: [
                "#2210: 버그, windows, #2188과 중복.",
                "#2214에 버전과 재현 단계가 없습니다. 요청할까요?",
            ],
        },
        "briefing" => BotTemplateLocalized {
            name: "프로젝트 브리핑",
            description: "선택한 프로젝트의 주간 브리핑입니다.",
            first_chat: "선택한 프로젝트에서 바뀐 점, 막힌 점, 결정이 필요한 점을 정리합니다.",
            watches: "Linear 프로젝트와 GitHub 저장소",
            does: "바뀐 점, 막힌 점, 결정이 필요한 점을 정리합니다.",
            reports: "이 채팅에서, 매주 금요일 오후 3시",
            needs_setup: None,
            examples: [
                "모바일 v2: 이슈 6건 완료, 2건은 디자인 대기 중입니다.",
                "결정 필요: KRL-902, 푸시 권한 문구.",
            ],
        },
        "docs-upkeep" => BotTemplateLocalized {
            name: "문서 관리",
            description: "병합된 코드와 더 이상 맞지 않는 문서를 알려 줍니다.",
            first_chat: "지난주에 병합된 PR을 읽고, 이제 내용이 틀려진 문서 페이지를 정리합니다.",
            watches: "선택한 저장소의 병합된 PR과 문서",
            does: "병합된 내용과 맞지 않는 문서 페이지를 지금 틀린 줄과 함께 정리합니다.",
            reports: "이 채팅에서, 매주 수요일 오전 10시",
            needs_setup: None,
            examples: [
                "docs/remote.md에는 SSH에 재시작이 필요하다고 되어 있지만, #4108에서 이미 없어졌습니다.",
                "옛 설정 이름이 남은 페이지가 1개 더 있습니다.",
            ],
        },
        "spec-drafts" => BotTemplateLocalized {
            name: "스펙 초안 작성",
            description: "논의 내용을 공유할 수 있는 짧은 스펙으로 정리합니다.",
            first_chat: "Slack 스레드나 문서를 건네 주세요. 한 페이지 스펙 초안을 작성하고 정해지지 않은 부분은 질문합니다.",
            watches: "건네 주신 Slack 스레드와 문서",
            does: "문제, 결정, 범위, 열린 질문을 담은 한 페이지 스펙 초안을 작성합니다.",
            reports: "이 채팅에서, 요청할 때",
            needs_setup: None,
            examples: [
                "초안: \"봇 공유 v2\". 결정 3건, 열린 질문 2건.",
                "내 Drive에 문서로 저장했습니다.",
            ],
        },
        "backlog-cleanup" => BotTemplateLocalized {
            name: "백로그 정리",
            description: "오래된 이슈, 중복 이슈, 담당자 없는 이슈를 찾습니다.",
            first_chat: "선택한 팀에서 60일 동안 변동이 없는 이슈, 중복으로 보이는 이슈, 담당자가 없는 이슈를 정리합니다.",
            watches: "선택한 팀의 Linear 이슈",
            does: "오래된 이슈, 중복으로 보이는 이슈, 담당자 없는 이슈를 정리합니다.",
            reports: "이 채팅에서, 매월 1일",
            needs_setup: None,
            examples: [
                "8월 이후 변동이 없는 이슈 14건.",
                "KRL-511과 KRL-688은 같은 버그로 보입니다.",
            ],
        },
        "incident-notes" => BotTemplateLocalized {
            name: "장애 기록",
            description: "장애 채널의 타임라인을 기록하고 회고 문서 초안을 작성합니다.",
            first_chat: "선택한 장애 채널과 스레드를 따라가며 시각이 찍힌 타임라인을 기록하고, 장애가 끝나면 비난 없는 회고 문서 초안을 작성합니다.",
            watches: "선택한 장애 채널과 그 스레드",
            does: "시각이 찍힌 타임라인을 기록한 뒤 비난 없는 회고 문서 초안을 작성합니다.",
            reports: "이 채팅에서, 장애 중과 장애 후",
            needs_setup: None,
            examples: [
                "14:02 알림 발생, 14:09 롤백 시작, 14:21 오류 정상화.",
                "회고 문서 초안이 준비되었습니다.",
            ],
        },
        "oncall-handoff" => BotTemplateLocalized {
            name: "온콜 인수인계",
            description: "알림, 장애, 남은 후속 조치를 주간으로 요약합니다.",
            first_chat: "지난주의 알림 채널과 장애 이슈를 읽고 인수인계 문서를 작성합니다.",
            watches: "내 알림 채널과 장애 이슈",
            does: "한 주의 알림과 장애를 요약하고 남은 후속 조치를 정리합니다.",
            reports: "이 채팅에서, 매주 금요일 오후 4시",
            needs_setup: Some("호출 도구 커넥터가 없어 Slack에 올라온 알림만 읽습니다."),
            examples: [
                "알림 12건, 장애 2건. cell-3의 디스크 알림이 5번 발생했습니다.",
                "후속 조치 3건이 아직 열려 있습니다.",
            ],
        },
        "followup" => BotTemplateLocalized {
            name: "답장할 항목",
            description: "아직 답장하지 않은 항목을 알려 줍니다.",
            first_chat: "Slack 스레드와 이슈 댓글에서 아직 답하지 않은 나에게 온 질문과 내가 하겠다고 말한 일을 찾습니다.",
            watches: "Slack 스레드와 Linear 댓글",
            does: "아직 답하지 않은 나에게 온 질문과 내가 하겠다고 말한 일을 찾습니다.",
            reports: "이 채팅에서, 매일 오후 4시",
            needs_setup: None,
            examples: [
                "2일 전 #design에서 팀원에게 \"내일 확인해 볼게요\"라고 말했습니다.",
                "KRL-881에 어제 온 질문이 있습니다.",
            ],
        },
        "standup" => BotTemplateLocalized {
            name: "데일리 스탠드업 노트",
            description: "어제 나와 에이전트가 한 일과 다음 할 일을 정리합니다.",
            first_chat: "내 워크스페이스, 병합된 PR, 상태가 바뀐 이슈를 바탕으로 어제 노트를 작성합니다. 팀이 보는 곳에는 직접 복사해 붙여넣으세요.",
            watches: "내 워크스페이스, PR, 이슈",
            does: "어제 노트와 오늘 계획을 작성합니다.",
            reports: "이 채팅에서, 평일 오전 9시",
            needs_setup: None,
            examples: [
                "어제: #4121 병합(릴레이 재시도). 에이전트가 워크스페이스 2개를 완료했습니다.",
                "오늘: KRL-702, #4130 리뷰.",
            ],
        },
        "email-digest" => BotTemplateLocalized {
            name: "이메일 요약",
            description: "하루 두 번, 내 답장이 필요한 이메일을 알려 줍니다.",
            first_chat: "오늘 받은 편지함을 읽고 답장이 필요한 이메일을 최신순으로 정리합니다. 이메일은 절대 보내지 않습니다.",
            watches: "내 받은 편지함",
            does: "답장이 필요한 이메일을 최신순으로 정리합니다. 이메일은 보내지 않습니다.",
            reports: "이 채팅에서, 평일 오전 9시와 오후 2시",
            needs_setup: None,
            examples: [
                "답장이 필요한 메일 2건: 보안 리뷰 일정, 청구서 문의.",
                "뉴스레터 14건은 건너뛰었습니다.",
            ],
        },
        "meeting-prep" => BotTemplateLocalized {
            name: "미팅 준비",
            description: "미팅마다 관련된 이슈, PR, 문서를 미리 정리합니다.",
            first_chat: "오늘 캘린더를 보고 미팅마다 짧은 준비 노트를 작성합니다.",
            watches: "내 캘린더",
            does: "미팅 전에 관련된 이슈, PR, 문서를 정리합니다.",
            reports: "이 채팅에서, 각 미팅 전에",
            needs_setup: None,
            examples: [
                "11시 모바일 싱크: KRL-902는 결정이 필요하고, #4130이 내 리뷰를 기다립니다.",
                "문서: \"푸시 권한 문구\".",
            ],
        },
        _ => return None,
    })
}

#[must_use]
pub fn bot_template(id: &str, language: Language) -> Option<BotTemplateLocalized> {
    match language {
        Language::Ko => bot_template_ko(id),
        Language::En => None,
        Language::Zh => bot_template_zh(id),
    }
}

#[must_use]
pub fn bot_template_schedule(
    tpl_id: &str,
    sched_id: &str,
    language: Language,
) -> Option<(&'static str, &'static str)> {
    match language {
        Language::Ko => bot_template_schedule_ko(tpl_id, sched_id),
        Language::En => None,
        Language::Zh => bot_template_schedule_zh(tpl_id, sched_id),
    }
}

#[must_use]
pub fn bot_template_event(
    tpl_id: &str,
    event_id: &str,
    language: Language,
) -> Option<&'static str> {
    match language {
        Language::Ko => bot_template_event_ko(tpl_id, event_id),
        Language::En => None,
        Language::Zh => bot_template_event_zh(tpl_id, event_id),
    }
}

#[must_use]
pub fn bot_skill(skill_id: &str, language: Language) -> Option<(&'static str, &'static str)> {
    match language {
        Language::Ko => bot_skill_ko(skill_id),
        Language::En => None,
        Language::Zh => bot_skill_zh(skill_id),
    }
}

#[must_use]
pub fn bot_mcp_app_desc(id: &str, language: Language) -> Option<&'static str> {
    match language {
        Language::Ko => bot_mcp_app_desc_ko(id),
        Language::En => None,
        Language::Zh => bot_mcp_app_desc_zh(id),
    }
}

#[must_use]
pub fn bot_template_schedule_ko(
    tpl_id: &str,
    sched_id: &str,
) -> Option<(&'static str, &'static str)> {
    Some(match (tpl_id, sched_id) {
        ("dependency-updates", "weekly-check") => {
            ("매주 월요일 오전 9시", "새 보안 권고와 메이저 버전")
        }
        ("unreviewed-work", "daily-list") => ("평일 오전 9시", "검토를 기다리는 완료된 작업"),
        ("workspace-cleanup", "weekly-list") => {
            ("매주 금요일 오후 4시", "삭제할 수 있는 워크스페이스")
        }
        ("security-check", "weekly-review") => ("매주 월요일 오전 9시", "이번 주에 병합된 변경"),
        ("release", "readiness-list") => ("평일 오전 9시", "준비 상태 목록"),
        ("ci-failures", "flaky-list") => ("매주 월요일 오전 9시", "불안정한 체크"),
        ("support", "unanswered") => ("평일 오전 9시~오후 5시, 2시간마다", "답변 없는 질문"),
        ("feedback", "weekly-themes") => ("매주 월요일 오전 9시", "이번 주 주제"),
        ("briefing", "weekly-brief") => ("매주 금요일 오후 3시", "브리핑"),
        ("docs-upkeep", "weekly-docs") => ("매주 수요일 오전 10시", "수정할 문서"),
        ("backlog-cleanup", "monthly-list") => ("매월 1일 오전 9시", "정리 목록"),
        ("oncall-handoff", "weekly-handoff") => ("매주 금요일 오후 4시", "인수인계"),
        ("followup", "daily-owed") => ("매일 오후 4시", "아직 남은 답장"),
        ("standup", "daily-notes") => ("평일 오전 9시", "스탠드업 노트"),
        ("email-digest", "morning") => ("평일 오전 9시", "내 답장이 필요한 이메일"),
        ("email-digest", "afternoon") => ("평일 오후 2시", "내 답장이 필요한 이메일"),
        _ => return None,
    })
}

#[must_use]
pub fn bot_template_event_ko(tpl_id: &str, event_id: &str) -> Option<&'static str> {
    Some(match (tpl_id, event_id) {
        ("pr-review", "review-requested") => "PR 리뷰를 요청받을 때 · 리뷰하고 이 채팅에 올리기",
        ("bug-investigation", "linear-assigned") => "Linear 이슈가 나에게 할당될 때 · 조사하기",
        ("security-check", "pr-merged") => "PR이 병합될 때 · 확인하기",
        ("ci-failures", "check-failed") => {
            "체크가 실패할 때 · 불안정한 체크인지 진짜 실패인지 알려 주기"
        }
        ("deploy-watch", "deploy-called") => "배포 도구가 호출할 때 · 배포 요약하기",
        ("bug-intake", "bug-posted") => "버그 채널에 누군가 글을 올릴 때 · 이슈 초안 작성하기",
        ("issue-triage", "issue-opened") => "이슈가 열릴 때 · 라벨과 중복 후보 제안하기",
        ("incident-notes", "incident-posted") => {
            "장애 채널에 누군가 글을 올릴 때 · 타임라인에 추가하기"
        }
        ("meeting-prep", "meeting-soon") => "미팅 15분 전 · 준비 노트",
        _ => return None,
    })
}

#[must_use]
pub fn bot_skill_ko(skill_id: &str) -> Option<(&'static str, &'static str)> {
    Some(match skill_id {
        "pr-review-checklist" => (
            "PR 리뷰 체크리스트",
            "diff에서 동작 변경, 빠진 테스트, 위험한 수정을 읽어내고 각 지적마다 근거를 제시합니다.",
        ),
        "bug-reproduction" => (
            "버그 재현 절차",
            "원인을 찾기 전에 버그를 보여 주는 정확한 단계를 먼저 기록합니다.",
        ),
        "ci-failure-triage" => (
            "CI 실패 분류",
            "불안정한 체크, 진짜 실패, 인프라 문제를 구분하고 문제가 시작된 커밋을 찾습니다.",
        ),
        "release-readiness" => (
            "릴리스 준비 점검",
            "릴리스를 막는 요소와 목록 작성 방법: 체크, 리뷰, 열린 블로커.",
        ),
        "release-notes-style" => (
            "릴리스 노트 작성 규칙",
            "사용자용 노트: 신규, 수정, 변경. 리팩터링과 코드명은 제외합니다.",
        ),
        "dependency-upgrade" => (
            "의존성 업그레이드",
            "한 번에 한 그룹씩 업그레이드하고, 변경 내역을 읽고, 테스트를 실행하고, 그룹마다 PR을 하나씩 만듭니다.",
        ),
        "security-checklist" => (
            "보안 체크리스트",
            "변경에서 살펴볼 시크릿, 인젝션, 인증 확인, 안전하지 않은 기본값.",
        ),
        "issue-triage" => (
            "이슈 분류",
            "라벨을 붙이고, 중복을 찾고, 빠진 재현 정보를 댓글 하나로 요청합니다.",
        ),
        "feedback-themes" => (
            "피드백 주제 정리",
            "피드백을 개수와 짧은 인용문이 있는 주제별로 묶고, 기존 이슈를 연결합니다.",
        ),
        "status-brief" => (
            "상태 브리핑",
            "바뀐 점, 막힌 점, 결정이 필요한 점을 열 줄 이내 브리핑으로 정리합니다.",
        ),
        "spec-format" => ("스펙 형식", "한 페이지 스펙: 문제, 결정, 범위, 열린 질문."),
        "incident-timeline" => (
            "장애 타임라인",
            "시각이 찍힌 타임라인을 기록한 뒤 비난 없는 회고 문서 초안을 작성합니다.",
        ),
        "workspace-hygiene" => (
            "워크스페이스 정리 규칙",
            "워크스페이스가 완료되었거나 방치된 시점과, 삭제 전에 확인할 사항.",
        ),
        _ => return None,
    })
}

/// Korean descriptions for the 13 curated MCP apps in `krill_proto::bots::BOT_MCP_APPS`.
#[must_use]
pub fn bot_mcp_app_desc_ko(id: &str) -> Option<&'static str> {
    Some(match id {
        "vercel" => "배포 상태를 확인하고 로그를 읽습니다",
        "sentry" => "오류와 관련 이벤트를 살펴봅니다",
        "datadog" => "로그, 메트릭, 모니터를 검색합니다",
        "posthog" => "제품 분석 데이터와 피처 플래그를 조회합니다",
        "cloudflare" => "Workers, DNS 등 계정 리소스를 관리합니다",
        "supabase" => "데이터베이스를 조회하고 프로젝트를 관리합니다",
        "neon" => "SQL을 실행하고 Postgres 브랜치를 관리합니다",
        "netlify" => "사이트를 배포하고 빌드를 확인합니다",
        "gitlab" => "이슈와 머지 리퀘스트를 읽고 업데이트합니다",
        "context7" => "코드 라이브러리의 최신 문서와 예제를 조회합니다",
        "atlassian" => "Jira 이슈와 Confluence 페이지를 다룹니다",
        "notion" => "페이지를 검색하고 읽고 편집합니다",
        "stripe" => "결제, 고객, 구독 정보를 조회합니다",
        _ => return None,
    })
}

/// Simplified Chinese copy for the 24 built-in bot templates, imported from Orca `zh.json` (commit 83934625425e).
#[expect(
    clippy::too_many_lines,
    reason = "static Simplified Chinese localization table for all 24 built-in bot templates"
)]
#[must_use]
pub fn bot_template_zh(id: &str) -> Option<BotTemplateLocalized> {
    Some(match id {
        "pr-review" => BotTemplateLocalized {
            name: "PR 评审",
            description: "评审请你评审的 PR，并列出有风险的更改",
            first_chat: "先询问要覆盖哪些仓库，然后评审等待你评审的未关闭 PR，并把发现连同文件和行号发到这里。在你允许之前，它不会在 GitHub 上发表评论",
            watches: "你所选仓库中等待你评审的 PR",
            does: "逐一评审，列出有风险的更改和缺失的测试，并附上文件和行号",
            reports: "在这里，有人请求评审时",
            needs_setup: None,
            examples: [
                "#4121：重试计数器从不重置，因此第二次中断后会停止重试",
                "新的超时路径没有测试覆盖",
            ],
        },
        "bug-investigation" => BotTemplateLocalized {
            name: "Bug 调查",
            description: "复现报告的 Bug，并找出它的源头",
            first_chat: "给它一份 Bug 报告或议题链接。它会在新工作区中启动智能体，写下复现步骤，然后报告原因。只有在你同意后，它才会编写修复",
            watches: "你交给它的 Bug 报告，以及分配给你的 Linear 议题",
            does: "在新工作区中复现 Bug，找出它的源头，并提出修复方案",
            reports: "在这里，复现成功并找到原因时",
            needs_setup: None,
            examples: [
                "已在 Windows 上复现 KRL-640：当最后一行没有换行符时，粘贴会丢失这一行",
                "原因：粘贴结束标记在最后一个数据块之前就发出了。要开始修复吗？",
            ],
        },
        "dependency-updates" => BotTemplateLocalized {
            name: "依赖更新",
            description: "检查过时和存在漏洞的包，并提议升级",
            first_chat: "列出你选择的仓库中过时和存在漏洞的包，最紧急的排在最前。你同意后，智能体会为每组各开一个 PR",
            watches: "你所选仓库中的依赖包",
            does: "列出安全公告和过时的包，最紧急的排在最前；经同意后，每组用一个 PR 升级",
            reports: "在这里，每周一上午 9 点",
            needs_setup: None,
            examples: [
                "1 条安全公告：http-client 6.19 的高危问题已在 6.21 中修复",
                "4 个小版本升级可以合并到一个 PR 中",
            ],
        },
        "unreviewed-work" => BotTemplateLocalized {
            name: "未评审的智能体工作",
            description: "每天列出还没人看过的已完成智能体工作",
            first_chat: "列出智能体已完成、但其更改你既没有评审、也没有变成 PR 的工作区。智能体等待你时 Krill 已经会通知你；这里关注的是已完成的工作",
            watches: "你的 Krill 工作区",
            does: "列出智能体已完成、但其更改既无人评审、也无人开 PR 的工作区",
            reports: "在这里，工作日上午 9 点",
            needs_setup: None,
            examples: [
                "mobile-pairing 昨天完成，差异有 340 行，还没有 PR",
                "本周另有 2 个已完成",
            ],
        },
        "workspace-cleanup" => BotTemplateLocalized {
            name: "工作区清理",
            description: "找出已完成或已废弃的工作区，并提议移除",
            first_chat: "列出 PR 已合并或两周内没有变化的工作区，并注明未提交的更改。它只会移除你选中的工作区",
            watches: "你的 Krill 工作区及其 PR",
            does: "列出已完成或已废弃的工作区，并注明未提交的更改；只移除你选中的工作区",
            reports: "在这里，每周五下午 4 点",
            needs_setup: None,
            examples: [
                "6 个工作区已完成：它们的 PR 已在本周合并",
                "2 个文件夹自 10 月 20 日以来没有变化",
            ],
        },
        "security-check" => BotTemplateLocalized {
            name: "安全检查",
            description: "检查已合并的更改中是否有泄露的密钥和有风险的代码",
            first_chat: "评审你选择的仓库中上周合并的 PR，并列出需要复查的内容，附上文件和行号",
            watches: "你所选仓库中已合并的 PR",
            does: "检查其中是否有泄露的密钥、注入、缺失的鉴权和不安全的默认值",
            reports: "在这里，每周一上午 9 点以及 PR 合并时",
            needs_setup: None,
            examples: [
                "#4133 记录了完整的请求头，其中包括认证令牌",
                "本周没有其他问题",
            ],
        },
        "release" => BotTemplateLocalized {
            name: "发布就绪",
            description: "跟踪阻碍下一次发布的事项",
            first_chat: "维护一份简短的就绪清单：失败的检查、等待评审的 PR、未解决的阻碍项",
            watches: "PR、检查和工作区",
            does: "维护一份简短的就绪清单：失败的检查、等待评审的 PR、未解决的阻碍项",
            reports: "在这里，工作日上午",
            needs_setup: None,
            examples: [
                "1.5 被一项失败的检查阻碍：#4121 上的 typecheck",
                "还有两个 PR 需要评审：#4108、#4130",
            ],
        },
        "release-notes" => BotTemplateLocalized {
            name: "发行说明",
            description: "根据已合并的 PR 起草下一版的发行说明",
            first_chat: "找到上一个发布标签，按新增、修复、变更三组起草说明。你可以在这里编辑",
            watches: "自上次发布以来合并的 PR",
            does: "按新增、修复、变更三组，为用户起草发行说明",
            reports: "在这里，你提出要求时",
            needs_setup: None,
            examples: [
                "1.5 草稿：4 项新增，9 项修复，2 项变更",
                "最大变化：机器人可以分享技能",
            ],
        },
        "ci-failures" => BotTemplateLocalized {
            name: "CI 失败",
            description: "解释失败的检查，并维护一份不稳定检查的清单",
            first_chat: "读取最近两周的检查运行记录并列出不稳定的检查，然后解释你未关闭的 PR 上每项失败的检查。只有在你同意后，它才会开始修复",
            watches: "你所选仓库中的检查运行",
            does: "区分偶发失败和真实失败，解释每次失败，并维护一份不稳定检查的清单",
            reports: "在这里，每周一上午 9 点以及检查失败时",
            needs_setup: Some(
                "GitHub 暂时无法按分支筛选失败，因此机器人会查看仓库中的每一次失败，并跳过无关的失败。每次都会消耗一个回合",
            ),
            examples: [
                "#4130 typecheck：导出被重命名，漏改了两处调用。修复只需一次提交",
                "本周最不稳定：terminal-resize 测试，30 次运行中失败 4 次",
            ],
        },
        "deploy-watch" => BotTemplateLocalized {
            name: "部署监控",
            description: "发布每次部署的变更内容，并标出失败的部署",
            first_chat: "提供一个自动化地址供你的部署工具调用，然后根据每次部署上线的 PR 汇总该次部署",
            watches: "你的部署工具发来的调用",
            does: "根据每次部署上线的 PR 汇总该次部署，并标出失败的部署",
            reports: "在这里，每次部署后",
            needs_setup: Some("没有部署工具连接器：你需要手动把自动化地址添加到部署工具中"),
            examples: [
                "14:02 生产部署：5 个 PR，包括中继重试修复",
                "预发布部署在迁移时失败：列已存在",
            ],
        },
        "support" => BotTemplateLocalized {
            name: "支持分诊",
            description: "维护一份无人回答的问题清单",
            first_chat: "列出你选择的 Slack 频道中未被回答的问题并附上链接，同时注明哪些已有对应议题",
            watches: "你选择的 Slack 频道",
            does: "列出未被回答的问题并附上链接，并注明哪些已有对应的 Linear 议题",
            reports: "在这里，工作日每 2 小时一次",
            needs_setup: None,
            examples: [
                "自上午 11 点以来 #help 中有 3 个新问题。最早的一个：SSH 远程连接一直断开，已等待 2 小时",
                "“可以导出机器人吗？”已有 SUP-212",
            ],
        },
        "feedback" => BotTemplateLocalized {
            name: "反馈摘要",
            description: "把反馈整理成每周主题清单",
            first_chat: "把你选择的频道中过去一个月的反馈按主题归类，并附上数量和引述",
            watches: "Slack 反馈频道",
            does: "将反馈按主题归类，附上引述和数量，并关联已有的 Linear 议题",
            reports: "在这里，每周一上午 9 点",
            needs_setup: None,
            examples: [
                "最大主题：在 Windows 终端中粘贴，7 人反馈，已关联 KRL-640",
                "本周新增：3 人希望能导出机器人",
            ],
        },
        "bug-intake" => BotTemplateLocalized {
            name: "Bug 报告收集",
            description: "把 Slack 中的 Bug 报告变成带复现步骤的跟踪议题",
            first_chat: "读取你选择的频道，为每份新的 Bug 报告起草议题。只有在你批准后才会提交",
            watches: "报告 Bug 的 Slack 频道",
            does: "为每份 Bug 报告起草带复现步骤的 Linear 议题；获批后再提交",
            reports: "在这里，有人报告 Bug 时",
            needs_setup: None,
            examples: [
                "已起草：“macOS 27 上睡眠后终端卡死”，步骤取自话题",
                "可能与 KRL-702 重复",
            ],
        },
        "issue-triage" => BotTemplateLocalized {
            name: "GitHub 议题分诊",
            description: "为新议题添加标签、找出重复项，并索取缺失的细节",
            first_chat: "浏览你选择的仓库中过去一周的新议题，并在这里提议标签和重复项",
            watches: "你所选仓库中的新议题",
            does: "为每个新议题提议标签和重复项，并列出缺失的细节",
            reports: "在这里，有新议题时",
            needs_setup: None,
            examples: [
                "#2210：bug、windows，与 #2188 重复",
                "#2214 没有版本号或步骤。要请对方补充吗？",
            ],
        },
        "briefing" => BotTemplateLocalized {
            name: "项目简报",
            description: "每周为你选择的项目撰写简报",
            first_chat: "为你选择的项目写明有哪些变化、哪些受阻、哪些需要决策",
            watches: "Linear 项目和 GitHub 仓库",
            does: "写明有哪些变化、哪些受阻、哪些需要决策",
            reports: "在这里，每周五下午 3 点",
            needs_setup: None,
            examples: [
                "移动端 v2：关闭了 6 个议题，2 个在等设计",
                "需要决策：KRL-902，推送权限文案",
            ],
        },
        "docs-upkeep" => BotTemplateLocalized {
            name: "文档维护",
            description: "标出与已合并代码不再一致的文档",
            first_chat: "阅读上周合并的 PR，列出内容已经出错的文档页面",
            watches: "你所选仓库中已合并的 PR 和文档",
            does: "列出与已合并内容不再一致的文档页面，并指出现在出错的那一行",
            reports: "在这里，每周三上午 10 点",
            needs_setup: None,
            examples: [
                "docs/remote.md 仍写着 SSH 需要重启；#4108 已取消这一要求",
                "另有 1 个页面提到了旧的设置名称",
            ],
        },
        "spec-drafts" => BotTemplateLocalized {
            name: "规格起草",
            description: "把讨论整理成可分享的简短规格说明",
            first_chat: "给它一个 Slack 话题或文档。它会起草一页规格说明，并就尚未确定的事项提问",
            watches: "你交给它的 Slack 话题和文档",
            does: "起草一页规格说明：问题、决策、范围、待定问题",
            reports: "在这里，你提出要求时",
            needs_setup: None,
            examples: [
                "草稿：“机器人分享 v2”。3 项决策，2 个待定问题",
                "已作为文档保存到你的云端硬盘",
            ],
        },
        "backlog-cleanup" => BotTemplateLocalized {
            name: "待办清理",
            description: "找出长期无活动、重复和无人负责的议题",
            first_chat: "为你选择的团队列出 60 天无人处理的议题、可能重复的议题，以及无人负责的议题",
            watches: "你所选团队的 Linear 议题",
            does: "列出长期无活动的议题、可能重复的议题，以及无人负责的议题",
            reports: "在这里，每月 1 日",
            needs_setup: None,
            examples: [
                "14 个议题自 8 月以来无人处理",
                "KRL-511 和 KRL-688 看起来是同一个 Bug",
            ],
        },
        "incident-notes" => BotTemplateLocalized {
            name: "事故记录",
            description: "在事故频道中维护时间线，并起草事后报告",
            first_chat: "关注你选择的事故频道及其话题，维护带时间戳的时间线，并在事故结束后起草不追责的事后报告",
            watches: "你选择的事故频道及其话题",
            does: "维护带时间戳的时间线，然后起草不追责的事后报告",
            reports: "在这里，事故期间和事故结束后",
            needs_setup: None,
            examples: [
                "14:02 告警触发；14:09 开始回滚；14:21 错误恢复正常",
                "事后报告草稿已就绪",
            ],
        },
        "oncall-handoff" => BotTemplateLocalized {
            name: "值班交接",
            description: "每周汇总告警、事故和未完成的跟进事项",
            first_chat: "读取过去一周的告警频道和事故议题，并撰写交接说明",
            watches: "你的告警频道和事故议题",
            does: "汇总本周的告警和事故，并列出未完成的跟进事项",
            reports: "在这里，每周五下午 4 点",
            needs_setup: Some("没有寻呼工具连接器：它只能读取发布在 Slack 中的告警"),
            examples: [
                "12 条告警，2 起事故。cell-3 的磁盘告警触发了 5 次",
                "还有 3 项跟进事项未完成",
            ],
        },
        "followup" => BotTemplateLocalized {
            name: "待你回复",
            description: "提醒你还欠着哪些回复",
            first_chat: "在 Slack 话题和议题评论中，找出问你但还没回复的问题，以及你答应要做的事",
            watches: "Slack 话题和 Linear 评论",
            does: "找出问你但还没回复的问题，以及你答应要做的事",
            reports: "在这里，每天下午 4 点",
            needs_setup: None,
            examples: [
                "2 天前你在 #design 中对一位队友说“我明天看看”",
                "KRL-881 中有一个昨天问你的问题",
            ],
        },
        "standup" => BotTemplateLocalized {
            name: "每日站会笔记",
            description: "你和你的智能体昨天做了什么，接下来做什么",
            first_chat: "根据你的工作区、已合并的 PR 和状态变更的议题撰写昨天的笔记。你再把它们复制到团队查看的地方",
            watches: "你的工作区、PR 和议题",
            does: "撰写昨天的笔记和今天的计划",
            reports: "在这里，工作日上午 9 点",
            needs_setup: None,
            examples: [
                "昨天：合并了 #4121（中继重试）。智能体完成了 2 个工作区",
                "今天：KRL-702，评审 #4130",
            ],
        },
        "email-digest" => BotTemplateLocalized {
            name: "邮件摘要",
            description: "每天两次，列出需要你回复的邮件",
            first_chat: "读取今天的收件箱，按从新到旧列出需要你回复的邮件。它从不发送邮件",
            watches: "你的收件箱",
            does: "按从新到旧列出需要你回复的邮件。从不发送邮件",
            reports: "在这里，工作日上午 9 点和下午 2 点",
            needs_setup: None,
            examples: [
                "2 封需要回复：安全评审日期，以及一个发票问题",
                "已跳过 14 封新闻通讯",
            ],
        },
        "meeting-prep" => BotTemplateLocalized {
            name: "会议准备",
            description: "每次会议前，列出会议相关的议题、PR 和文档",
            first_chat: "查看今天的日历，为每个会议撰写一份简短的准备笔记",
            watches: "你的日历",
            does: "每次会议前，列出会议相关的议题、PR 和文档",
            reports: "在这里，每次会议前",
            needs_setup: None,
            examples: [
                "11 点的移动端同步会：KRL-902 需要决策；#4130 正在等你处理",
                "文档：“推送权限文案”",
            ],
        },
        _ => return None,
    })
}

/// Simplified Chinese schedule copy `(when, what)` for built-in bot templates.
#[must_use]
pub fn bot_template_schedule_zh(
    tpl_id: &str,
    sched_id: &str,
) -> Option<(&'static str, &'static str)> {
    Some(match (tpl_id, sched_id) {
        ("dependency-updates", "weekly-check") => ("每周一上午 9 点", "新的安全公告和主版本"),
        ("unreviewed-work", "daily-list") => ("工作日上午 9 点", "等待评审的已完成工作"),
        ("workspace-cleanup", "weekly-list") => ("每周五下午 4 点", "可以移除的工作区"),
        ("security-check", "weekly-review") => ("每周一上午 9 点", "本周合并的更改"),
        ("release", "readiness-list") => ("工作日上午 9 点", "就绪清单"),
        ("ci-failures", "flaky-list") => ("每周一上午 9 点", "不稳定的检查"),
        ("support", "unanswered") => ("工作日上午 9 点至下午 5 点，每 2 小时一次", "未回答的问题"),
        ("feedback", "weekly-themes") => ("每周一上午 9 点", "本周主题"),
        ("briefing", "weekly-brief") => ("每周五下午 3 点", "简报"),
        ("docs-upkeep", "weekly-docs") => ("每周三上午 10 点", "需要更新的文档"),
        ("backlog-cleanup", "monthly-list") => ("每月 1 日上午 9 点", "清理清单"),
        ("oncall-handoff", "weekly-handoff") => ("每周五下午 4 点", "交接"),
        ("followup", "daily-owed") => ("每天下午 4 点", "你还欠着的回复"),
        ("standup", "daily-notes") => ("工作日上午 9 点", "站会笔记"),
        ("email-digest", "morning") => ("工作日上午 9 点", "需要你处理的邮件"),
        ("email-digest", "afternoon") => ("工作日下午 2 点", "需要你处理的邮件"),
        _ => return None,
    })
}

/// Simplified Chinese event copy (`trigger · action`) for built-in bot templates.
#[must_use]
pub fn bot_template_event_zh(tpl_id: &str, event_id: &str) -> Option<&'static str> {
    Some(match (tpl_id, event_id) {
        ("pr-review", "review-requested") => "当有人请你评审 PR 时 · 评审并发到这里",
        ("bug-investigation", "linear-assigned") => "当 Linear 议题分配给你时 · 调查它",
        ("security-check", "pr-merged") => "当 PR 合并时 · 检查它",
        ("ci-failures", "check-failed") => "当检查失败时 · 判断是偶发还是真实失败",
        ("deploy-watch", "deploy-called") => "当你的部署工具调用时 · 汇总这次部署",
        ("bug-intake", "bug-posted") => "当有人在你的 Bug 频道发消息时 · 起草议题",
        ("issue-triage", "issue-opened") => "当有新议题时 · 提议标签和重复项",
        ("incident-notes", "incident-posted") => "当有人在事故频道发消息时 · 添加到时间线",
        ("meeting-prep", "meeting-soon") => "会议开始前 15 分钟 · 准备笔记",
        _ => return None,
    })
}

/// Simplified Chinese `(name, description)` for the built-in bot template skills.
#[must_use]
pub fn bot_skill_zh(skill_id: &str) -> Option<(&'static str, &'static str)> {
    Some(match skill_id {
        "pr-review-checklist" => (
            "PR 评审清单",
            "阅读差异，查找行为变化、缺失的测试和有风险的修改；每项发现都要注明出处",
        ),
        "bug-reproduction" => ("Bug 复现", "在寻找原因之前，先写下能重现 Bug 的确切步骤"),
        "ci-failure-triage" => (
            "CI 失败分诊",
            "区分偶发的检查失败、真实失败和基础设施故障，并找出引入问题的提交",
        ),
        "release-readiness" => (
            "发布就绪检查",
            "哪些事项会阻碍发布以及如何列出：检查、评审、未解决的阻碍项",
        ),
        "release-notes-style" => (
            "发行说明风格",
            "面向用户的说明：新增、修复、变更；不写重构和代号",
        ),
        "dependency-upgrade" => (
            "依赖升级",
            "一次升级一组，阅读更新日志，运行测试，每组一个 PR",
        ),
        "security-checklist" => (
            "安全检查清单",
            "在更改中要检查的密钥、注入、鉴权检查和不安全的默认值",
        ),
        "issue-triage" => (
            "议题分诊",
            "添加标签、查找重复项，并在一条评论中索取缺失的复现细节",
        ),
        "feedback-themes" => (
            "反馈主题归纳",
            "将反馈按主题归类，附上数量和简短引述；关联已有议题",
        ),
        "status-brief" => ("状态简报", "变化、受阻、待决策：不到十行的简报"),
        "spec-format" => ("规格说明格式", "一页规格说明：问题、决策、范围、待定问题"),
        "incident-timeline" => (
            "事故时间线",
            "维护带时间戳的时间线，然后起草不追责的事后报告",
        ),
        "workspace-hygiene" => (
            "工作区整理规范",
            "工作区何时算已完成或已废弃，以及移除前要检查什么",
        ),
        _ => return None,
    })
}

/// Simplified Chinese descriptions for the 13 curated MCP apps in `krill_proto::bots::BOT_MCP_APPS`.
#[must_use]
pub fn bot_mcp_app_desc_zh(id: &str) -> Option<&'static str> {
    Some(match id {
        "vercel" => "查看部署并阅读其日志",
        "sentry" => "调查错误及其背后的事件",
        "datadog" => "搜索日志、指标和监控",
        "posthog" => "查询产品分析和功能开关",
        "cloudflare" => "管理 Workers、DNS 以及账号的其他内容",
        "supabase" => "查询数据库并管理项目",
        "neon" => "运行 SQL 并管理 Postgres 分支",
        "netlify" => "部署网站并检查其构建",
        "gitlab" => "读取和更新议题与合并请求",
        "context7" => "代码库的最新文档和示例",
        "atlassian" => "Jira 议题和 Confluence 页面",
        "notion" => "搜索、阅读和编辑页面",
        "stripe" => "查询付款、客户和订阅",
        _ => return None,
    })
}

#[cfg(test)]
mod bot_localization_tests {
    use super::{
        Language, bot_mcp_app_desc, bot_skill, bot_template, bot_template_event,
        bot_template_schedule,
    };
    use krill_proto::bots::{
        BOT_MCP_APPS, BUILTIN_BOT_SKILLS, BUILTIN_BOT_TEMPLATES, template_proposal,
    };

    fn assert_chinese_copy(field: &str, value: &str) {
        assert!(!value.trim().is_empty(), "{field} must not be empty");
        assert!(
            !value.chars().any(|c| {
                ('\u{ac00}'..='\u{d7a3}').contains(&c)
                    || ('\u{1100}'..='\u{11ff}').contains(&c)
                    || ('\u{3130}'..='\u{318f}').contains(&c)
            }),
            "{field} must not contain Hangul: {value}"
        );
        assert!(
            !value.to_ascii_lowercase().contains("orca") && !value.contains("ORC-"),
            "{field} must not contain Orca brand leftovers: {value}"
        );
    }

    #[test]
    fn simplified_chinese_bot_catalog_is_complete_and_translated() {
        assert_eq!(BUILTIN_BOT_TEMPLATES.len(), 24);
        assert_eq!(BUILTIN_BOT_SKILLS.len(), 13);
        assert_eq!(BOT_MCP_APPS.len(), 13);

        for tpl in BUILTIN_BOT_TEMPLATES {
            assert!(
                bot_template(tpl.id, Language::En).is_none(),
                "English template copy should fall back to the catalog: {}",
                tpl.id
            );
            let zh = bot_template(tpl.id, Language::Zh)
                .unwrap_or_else(|| panic!("missing zh template translation for {}", tpl.id));
            let en = template_proposal(tpl);

            for (field, value) in [
                ("name", zh.name),
                ("description", zh.description),
                ("first_chat", zh.first_chat),
                ("watches", zh.watches),
                ("does", zh.does),
                ("reports", zh.reports),
                ("example.0", zh.examples[0]),
                ("example.1", zh.examples[1]),
            ] {
                assert_chinese_copy(&format!("{}:{field}", tpl.id), value);
            }
            if let Some(needs_setup) = zh.needs_setup {
                assert_chinese_copy(&format!("{}:needs_setup", tpl.id), needs_setup);
            }

            assert_ne!(zh.name, tpl.name, "{}: name", tpl.id);
            assert_ne!(zh.description, tpl.description, "{}: description", tpl.id);
            assert_ne!(zh.first_chat, tpl.first_chat, "{}: first_chat", tpl.id);
            assert_ne!(
                zh.watches,
                en.watches.as_deref().unwrap_or_default(),
                "{}: watches",
                tpl.id
            );
            assert_ne!(
                zh.does,
                en.does.as_deref().unwrap_or_default(),
                "{}: does",
                tpl.id
            );
            assert_ne!(
                zh.reports,
                en.reports.as_deref().unwrap_or_default(),
                "{}: reports",
                tpl.id
            );
            for (index, example) in zh.examples.iter().enumerate() {
                assert_ne!(*example, tpl.example[index], "{}: example.{index}", tpl.id);
            }

            for sched in tpl.schedules {
                let (when, what) = bot_template_schedule(tpl.id, sched.id, Language::Zh)
                    .unwrap_or_else(|| {
                        panic!(
                            "missing zh schedule translation for {}:{}",
                            tpl.id, sched.id
                        )
                    });
                assert_chinese_copy(&format!("{}:schedule:{}:when", tpl.id, sched.id), when);
                assert_chinese_copy(&format!("{}:schedule:{}:what", tpl.id, sched.id), what);
            }
            for event in tpl.events {
                let copy =
                    bot_template_event(tpl.id, event.id, Language::Zh).unwrap_or_else(|| {
                        panic!("missing zh event translation for {}:{}", tpl.id, event.id)
                    });
                assert_chinese_copy(&format!("{}:event:{}", tpl.id, event.id), copy);
            }
        }

        for skill in BUILTIN_BOT_SKILLS {
            let (name, description) = bot_skill(skill.name, Language::Zh)
                .unwrap_or_else(|| panic!("missing zh skill translation for {}", skill.name));
            assert_chinese_copy(&format!("skill:{}:name", skill.name), name);
            assert_chinese_copy(&format!("skill:{}:description", skill.name), description);
        }

        for app in BOT_MCP_APPS {
            let description = bot_mcp_app_desc(app.id, Language::Zh)
                .unwrap_or_else(|| panic!("missing zh MCP app description for {}", app.id));
            assert_chinese_copy(&format!("mcp:{}:description", app.id), description);
        }
    }
}

#[cfg(test)]
mod platform_shortcut_tests {
    use super::*;

    #[test]
    fn remote_pairing_copy_is_platform_neutral_in_both_languages() {
        for message in link_ui::ALL.iter().chain([
            &catalog::settings::TAB_REMOTE_KRILL_DESC,
            &catalog::mobile::PAGE_DESC,
            &catalog::settings::SSH_DESC,
            &catalog::settings::SSH_KEYGEN_CONFIRM_PROMPT,
            &catalog::settings::SSH_REGISTER_STARTED,
            &catalog::settings::SSH_AUTH_USER_HINT,
        ]) {
            for language in [Language::Ko, Language::En, Language::Zh] {
                let copy = message.in_language(language).to_ascii_lowercase();
                assert!(!copy.contains("mac"), "{}: {copy}", message.id);
                assert!(!copy.contains("맥"), "{}: {copy}", message.id);
            }
        }
        assert_eq!(
            link_ui::DEFAULT_DEVICE_NAME.in_language(Language::En),
            "My computer"
        );
        assert_eq!(
            link_ui::USER_MAC_NAME.in_language(Language::Ko),
            "{user}의 컴퓨터"
        );
    }

    #[test]
    fn zh_cn_selector_copy_and_banner_are_translated() {
        assert_eq!(
            catalog::settings::ZH_CN.in_language(Language::Zh),
            "简体中文"
        );
        let banner = catalog::chat::HOME_BANNER_LABEL.format_in(Language::Zh, &[("name", "Krill")]);
        assert_eq!(banner, "打开Krill的页面");
    }

    #[test]
    fn catalog_shortcut_hints_match_platform_bindings() {
        use catalog::{security, settings, shell};
        if cfg!(target_os = "macos") {
            assert_eq!(shell::SHORTCUT_NEW_TAB.in_language(Language::En), "⌘T");
            assert_eq!(settings::SEARCH_HINT_CMD_F.in_language(Language::En), "⌘F");
        } else {
            for message in ALL {
                for language in [Language::Ko, Language::En, Language::Zh] {
                    assert!(
                        !message.in_language(language).contains(['⌘', '⌥', '⇧', '⌃']),
                        "{}",
                        message.id
                    );
                }
            }
            assert_eq!(
                shell::SHORTCUT_NEW_TAB.in_language(Language::En),
                "Ctrl+Shift+T"
            );
            assert_eq!(
                settings::SEARCH_HINT_CMD_F.in_language(Language::En),
                "Ctrl+Shift+F"
            );
            assert_eq!(
                security::LINK_HINT.in_language(Language::En),
                "Ctrl+click to open"
            );
        }
    }

    #[test]
    fn bot_refusal_ko_formats_versions_hosts_and_translates_detail() {
        use krill_proto::bots::{BotRefusalCode, BotSessionRefusal};

        let too_old = BotSessionRefusal::cli_too_old("hermes", "0.20.5", "0.23.0");
        let ko_msg = super::format_bot_refusal_ko(&too_old, Some("이 컴퓨터"));
        assert!(
            ko_msg.contains("Hermes") && ko_msg.contains("0.20.5") && ko_msg.contains("0.23.0"),
            "{ko_msg}"
        );
        let no_host = super::format_bot_refusal_ko(&too_old, None);
        assert!(!no_host.contains("이 컴퓨터"), "{no_host}");

        let spawn_err = BotSessionRefusal {
            code: BotRefusalCode::SpawnFailed,
            agent: Some("claude".to_owned()),
            installed_version: None,
            minimum_version: None,
            detail: Some("remote host disconnected".to_owned()),
        };
        let ko_spawn = super::format_bot_refusal_ko(&spawn_err, None);
        assert!(
            ko_spawn
                .contains(catalog::settings::REMOTE_HOST_DISCONNECTED.in_language(Language::Ko)),
            "{ko_spawn}"
        );
    }

    #[test]
    fn bot_refusal_zh_formats_hosts_and_translates_detail() {
        use krill_proto::bots::{BotRefusalCode, BotSessionRefusal};

        let too_old = BotSessionRefusal::cli_too_old("hermes", "0.20.5", "0.23.0");
        let zh_msg = super::format_bot_refusal_zh(&too_old, Some("Mac"));
        assert!(
            zh_msg.contains("Mac上的")
                && zh_msg.contains("Hermes")
                && zh_msg.contains("0.20.5")
                && zh_msg.contains("0.23.0"),
            "{zh_msg}"
        );
        let no_host = super::format_bot_refusal_zh(&too_old, None);
        assert!(!no_host.contains("上的"), "{no_host}");

        let unknown = BotSessionRefusal {
            code: BotRefusalCode::UnknownAgent,
            agent: Some("claude".to_owned()),
            installed_version: None,
            minimum_version: None,
            detail: None,
        };
        assert_eq!(
            super::format_bot_refusal_zh(&unknown, Some("Mac")),
            "在Mac上无法使用“Claude Code”智能体。"
        );
        assert_eq!(
            super::format_bot_refusal_zh(&unknown, None),
            "无法使用“Claude Code”智能体。"
        );

        let spawn_err = BotSessionRefusal {
            code: BotRefusalCode::SpawnFailed,
            agent: Some("claude".to_owned()),
            installed_version: None,
            minimum_version: None,
            detail: Some("remote host disconnected".to_owned()),
        };
        let zh_spawn = super::format_bot_refusal_zh(&spawn_err, Some("Mac"));
        assert!(
            zh_spawn.starts_with("无法在Mac上启动 Claude Code 聊天："),
            "{zh_spawn}"
        );
        assert!(
            zh_spawn
                .contains(catalog::settings::REMOTE_HOST_DISCONNECTED.in_language(Language::Zh)),
            "{zh_spawn}"
        );
        let zh_spawn_no_host = super::format_bot_refusal_zh(&spawn_err, None);
        assert!(
            zh_spawn_no_host.starts_with("无法启动 Claude Code 聊天："),
            "{zh_spawn_no_host}"
        );

        let unsupported = BotSessionRefusal {
            code: BotRefusalCode::HostUnsupported,
            agent: None,
            installed_version: None,
            minimum_version: None,
            detail: None,
        };
        assert_eq!(
            super::format_bot_refusal_zh(&unsupported, Some("Mac")),
            "在Mac上暂不支持聊天。"
        );
        assert_eq!(
            super::format_bot_refusal_zh(&unsupported, None),
            "暂不支持聊天。"
        );
    }

    #[test]
    fn bots_sidebar_section_title_is_translated_in_korean() {
        assert_eq!(
            catalog::bots::SB_SECTION_TITLE.in_language(Language::Ko),
            "봇"
        );
        assert_eq!(
            catalog::bots::SB_SECTION_TITLE.in_language(Language::En),
            "Bots"
        );
    }

    #[test]
    fn project_filter_search_i18n_keys_complete_ko_en() {
        use catalog::sidebar;

        assert_eq!(
            sidebar::NO_MATCHING_PROJECTS.in_language(Language::Ko),
            "일치하는 프로젝트 없음"
        );
        assert_eq!(
            sidebar::NO_MATCHING_PROJECTS.in_language(Language::En),
            "No matching projects"
        );
        for message in [
            sidebar::PROJECT_SEARCH_PLACEHOLDER,
            sidebar::PROJECT_SEARCH_CLEAR,
            sidebar::NO_MATCHING_PROJECTS,
        ] {
            assert!(
                !message.in_language(Language::Ko).trim().is_empty(),
                "missing Korean translation for {}",
                message.id
            );
            assert!(
                !message.in_language(Language::En).trim().is_empty(),
                "missing English translation for {}",
                message.id
            );
        }
        for message in ALL {
            assert!(
                !message.in_language(Language::Ko).trim().is_empty(),
                "missing Korean translation for {}",
                message.id
            );
            assert!(
                !message.in_language(Language::En).trim().is_empty(),
                "missing English translation for {}",
                message.id
            );
        }
    }

    #[test]
    fn open_in_and_pinned_close_detail_format_correctly_in_ko_and_en() {
        assert_eq!(
            catalog::sidebar::OPEN_IN.format_in(Language::Ko, &[("app", "VS Code")]),
            "VS Code에서 열기"
        );
        assert_eq!(
            catalog::sidebar::OPEN_IN.format_in(Language::En, &[("app", "VS Code")]),
            "Open in VS Code"
        );
        for lang in [Language::Ko, Language::En, Language::Zh] {
            let formatted =
                catalog::shell::PINNED_CLOSE_DETAIL.format_in(lang, &[("title", "my-tab")]);
            assert!(formatted.contains("my-tab"), "{formatted}");
            assert!(!formatted.contains("{title}"), "{formatted}");
        }
        assert_eq!(
            catalog::updater_relaunch::UPDATE_ERR_DIR_NOT_WRITABLE
                .format_in(Language::Ko, &[("path", "/Applications")]),
            "설치 폴더에 쓸 수 없습니다: /Applications"
        );
        assert_eq!(
            catalog::updater_relaunch::UPDATE_ERR_DIR_NOT_WRITABLE
                .format_in(Language::En, &[("path", "/Applications")]),
            "Install directory is not writable: /Applications"
        );
        assert_eq!(
            catalog::settings::CLEANUP_POLICY_SECTION.in_language(Language::Ko),
            "워크스페이스 정리 정책"
        );
        assert_eq!(
            catalog::settings::CLEANUP_POLICY_SECTION.in_language(Language::En),
            "Workspace cleanup policy"
        );
        assert_eq!(
            catalog::settings::CLEANUP_POLICY_KEEP_WHEN_DESC.in_language(Language::Ko),
            "정책 기반 정리 시 미커밋 변경만 보호할지 무시된 로컬 파일까지 보호할지 정합니다."
        );
        assert_eq!(
            catalog::settings::CLEANUP_POLICY_KEEP_WHEN_DESC.in_language(Language::En),
            "Choose whether policy-based cleanup protects uncommitted changes only or also ignored local files."
        );
    }

    #[test]
    fn thinking_translation_i18n_keys_complete_ko_en() {
        assert_eq!(
            catalog::settings::TRANSLATE_THINKING_TITLE.in_language(Language::Ko),
            "생각 과정 자동 번역"
        );
        assert_eq!(
            catalog::settings::TRANSLATE_THINKING_TITLE.in_language(Language::En),
            "Auto-translate thinking"
        );
        assert_eq!(
            catalog::settings::TRANSLATE_THINKING_DESC.in_language(Language::Ko),
            "한국어 또는 중국어(간체) 설정 시 영어로 출력되는 에이전트 생각 과정을 실시간으로 해당 언어로 번역합니다."
        );
        assert_eq!(
            catalog::settings::TRANSLATE_THINKING_DESC.in_language(Language::En),
            "Automatically translate English agent thinking into Korean or Simplified Chinese when that UI language is active."
        );
        assert_eq!(
            catalog::settings::TRANSLATE_THINKING_DESC.in_language(Language::Zh),
            "当界面语言为韩语或简体中文时，自动将英文智能体思考过程实时翻译为该语言。"
        );
        assert_eq!(
            catalog::chat::SHOW_ORIGINAL_THINKING.in_language(Language::Ko),
            "원문 보기"
        );
        assert_eq!(
            catalog::chat::SHOW_ORIGINAL_THINKING.in_language(Language::En),
            "Show original"
        );
        assert_eq!(
            catalog::chat::SHOW_TRANSLATED_THINKING.in_language(Language::Ko),
            "번역 보기"
        );
        assert_eq!(
            catalog::chat::SHOW_TRANSLATED_THINKING.in_language(Language::En),
            "Show translation"
        );
        assert_eq!(
            catalog::chat::THINKING_TRANSLATED_BADGE.in_language(Language::Ko),
            "번역됨"
        );
        assert_eq!(
            catalog::chat::THINKING_TRANSLATED_BADGE.in_language(Language::En),
            "Translated"
        );
    }
}
