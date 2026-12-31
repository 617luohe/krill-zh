//! Simplified Chinese bot-template copy and refusal wording.

use super::BotTemplateKo;

pub(super) fn format_bot_refusal_zh(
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
        .map(|detail| super::cached_notice_in(detail, super::Language::Zh));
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

/// Simplified Chinese copy for the 24 built-in bot templates, imported from Orca `zh.json` (commit 83934625425e).
#[expect(
    clippy::too_many_lines,
    reason = "static Simplified Chinese localization table for all 24 built-in bot templates"
)]
#[must_use]
pub(super) fn bot_template_zh(id: &str) -> Option<BotTemplateKo> {
    Some(match id {
        "pr-review" => BotTemplateKo {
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
        "bug-investigation" => BotTemplateKo {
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
        "dependency-updates" => BotTemplateKo {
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
        "unreviewed-work" => BotTemplateKo {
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
        "workspace-cleanup" => BotTemplateKo {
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
        "security-check" => BotTemplateKo {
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
        "release" => BotTemplateKo {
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
        "release-notes" => BotTemplateKo {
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
        "ci-failures" => BotTemplateKo {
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
        "deploy-watch" => BotTemplateKo {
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
        "support" => BotTemplateKo {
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
        "feedback" => BotTemplateKo {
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
        "bug-intake" => BotTemplateKo {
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
        "issue-triage" => BotTemplateKo {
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
        "briefing" => BotTemplateKo {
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
        "docs-upkeep" => BotTemplateKo {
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
        "spec-drafts" => BotTemplateKo {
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
        "backlog-cleanup" => BotTemplateKo {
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
        "incident-notes" => BotTemplateKo {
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
        "oncall-handoff" => BotTemplateKo {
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
        "followup" => BotTemplateKo {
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
        "standup" => BotTemplateKo {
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
        "email-digest" => BotTemplateKo {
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
        "meeting-prep" => BotTemplateKo {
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
pub(super) fn bot_template_schedule_zh(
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
pub(super) fn bot_template_event_zh(tpl_id: &str, event_id: &str) -> Option<&'static str> {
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
pub(super) fn bot_skill_zh(skill_id: &str) -> Option<(&'static str, &'static str)> {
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
pub(super) fn bot_mcp_app_desc_zh(id: &str) -> Option<&'static str> {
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
mod tests {
    use std::collections::BTreeSet;

    use super::super::{ALL, Language, link_ui};

    fn fields(template: &str) -> BTreeSet<&str> {
        template
            .split('{')
            .skip(1)
            .map(|field| {
                assert!(field.contains('}'), "unclosed placeholder: {field}");
                field.split_once('}').map_or(field, |(name, _)| name)
            })
            .collect()
    }

    #[test]
    fn zh_overlay_covers_all_catalog_messages_with_matching_placeholders() {
        for message in ALL.iter().chain(link_ui::ALL.iter()) {
            assert!(
                message.has_translation(Language::Zh),
                "missing zh translation: {}",
                message.id
            );
            let en = message.in_language(Language::En);
            let zh = message.in_language(Language::Zh);
            assert!(
                !zh.trim().is_empty(),
                "empty zh translation: {}",
                message.id
            );
            assert_eq!(fields(en), fields(zh), "{}", message.id);
        }
    }
}
