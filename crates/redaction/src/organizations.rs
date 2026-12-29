//! AstrLink Guard 0.1.3 has no organization class. Limit suffix matching
//! to a field, an employment/affiliation phrase or a standalone name.
use crate::{Result, rules::compile};
use regex::Regex;

pub(super) struct Organizations {
    anchor: Regex,
    name: Regex,
    standalone: Regex,
    english: Regex,
    affiliation: Regex,
    organizer: Regex,
}

impl Organizations {
    pub(super) fn new() -> Result<Self> {
        let suffix = concat!(
            "股份有限公司|有限责任公司|集团有限公司|有限公司|分公司|集团|",
            "研究院|研究所|设计院|事务所|实验室|工作室|发展中心|服务中心|",
            "博物馆|艺术馆|图书馆|档案馆|美术馆|文化馆|展览馆|纪念馆|科技馆|",
            "合作社|基金会|协会|联合会|学会|委员会|办公室|管理局|办事处|办公厅|人民法院|检察院|",
            "银行|分行|支行|医院|大学|学院|中学|小学|学校|出版社|公司"
        );
        // Scope the prefix to a single name. Connectors and sentence punctuation
        // delimit candidates; explicit dictionary terms can cover other forms.
        let body = r"[\p{Han}A-Za-z0-9０-９][\p{Han}A-Za-z0-9０-９()（）·&\-]*";
        Ok(Self {
            anchor: compile(concat!(
                r"(?:主办|承办|协办|运营|出品|合作|委托|执行)(?:方|单位|机构)[ \t　]*(?:是|为|[:：])[ \t　]*|",
                r"(?:工作单位|所属单位|所在单位|承办单位|合作单位|单位名称|机构名称|",
                r"组织名称|公司名称|所属机构|任职单位|签约机构|机构|单位|公司|甲方|乙方|",
                r"(?i:organization|company|employer))[ \t　]*[:：][ \t　]*|",
                r"(?:任职于|就职于|受聘于|供职于|就读于|来自|入职|加入|委托)[ \t　]*"
            ))?,
            organizer: compile(&format!(
                r"(?:由|委托)({body}(?:{suffix}))(?:主办|承办|组织|发起|协办|承接|出品|负责)"
            ))?,
            affiliation: compile(&format!(
                r"(?:在|于)({body}(?:{suffix}))(?:任职|任教|就职|工作|就读|上班|实习|学习|担任)"
            ))?,
            name: compile(&format!(r"^{body}(?:{suffix})"))?,
            standalone: compile(&format!(
                r#"(?m)(?:^|[，,；;、。“「《])[ \t　]*({body}(?:{suffix}))[ \t　]*"#
            ))?,
            english: compile(
                r"(?i-u)^[a-z][a-z0-9&' -]* (?:labs|inc\.?|llc|ltd\.?|limited|university|institute|foundation|corporation)",
            )?,
        })
    }

    pub(super) fn scan(
        &self,
        text: &str,
        mut emit: impl FnMut(usize, usize) -> Result<()>,
    ) -> Result<()> {
        let mut seen = std::collections::HashSet::new();
        let mut emit = |a, b| {
            if seen.insert((a, b)) {
                emit(a, b)
            } else {
                Ok(())
            }
        };
        for anchor in self.anchor.find_iter(text) {
            let s = &text[anchor.end()..];
            let s = s.trim_start_matches(['“', '「', '《', '"']);
            // Bound rescanning when a long field contains many overlapping anchors.
            let field = &s[..s.floor_char_boundary(1024.min(s.len()))];
            if let Some(m) = self.name.find(field).or_else(|| self.english.find(field)) {
                let a = text.len() - s.len();
                if plausible(m.as_str())
                    && !field[m.end()..].starts_with(|c: char| c.is_ascii_alphabetic())
                {
                    emit(a, a + m.len())?;
                }
            }
        }
        for capture in self
            .affiliation
            .captures_iter(text)
            .chain(self.organizer.captures_iter(text))
        {
            let m = capture.get(1).expect("affiliation capture");
            if plausible(m.as_str()) {
                emit(m.start(), m.end())?;
            }
        }
        for capture in self.standalone.captures_iter(text) {
            let m = capture.get(1).expect("name capture");
            let tail = &text[m.end()..];
            let at_end = tail.is_empty()
                || tail.starts_with(|c: char| {
                    c.is_whitespace() || "，,；;、。！？!?：:”」》".contains(c)
                });
            if at_end
                && plausible(m.as_str())
                && !self.anchor.is_match(m.as_str())
                && ![
                    "我", "本", "各", "该", "请", "去", "这", "那", "他", "她", "你", "欢迎",
                    "前往", "联系", "访问", "附近", "今天", "昨天", "我们", "所有", "一家", "对方",
                    "某",
                ]
                .iter()
                .any(|p| m.as_str().starts_with(p))
            {
                emit(m.start(), m.end())?;
            }
        }
        Ok(())
    }
}

fn plausible(name: &str) -> bool {
    ![
        "如何",
        "怎样",
        "什么",
        "一家",
        "一所",
        "一间",
        "这个",
        "某个",
        "是否",
        "可以",
        "注册一个",
        "请问",
    ]
    .iter()
    .any(|word| name.contains(word))
        && !matches!(
            name,
            "本公司"
                | "该公司"
                | "我公司"
                | "各公司"
                | "有限公司"
                | "有限责任公司"
                | "股份有限公司"
                | "母公司"
                | "子公司"
                | "分公司"
                | "总公司"
                | "贵公司"
                | "办公室"
                | "研究院"
                | "实验室"
                | "研究所"
                | "博物馆"
                | "图书馆"
                | "艺术馆"
                | "档案馆"
                | "科技馆"
                | "文化馆"
                | "美术馆"
                | "纪念馆"
                | "展览馆"
                | "工作室"
                | "管理局"
                | "大学"
                | "学校"
                | "医院"
                | "银行"
                | "公司"
        )
}
