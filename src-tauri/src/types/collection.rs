use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::extensions::ToAnyhow;

/// 合集（章节目录页）的详情。普通漫画页没有章节列表，不属于合集。
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Collection {
    /// 合集id
    pub id: i64,
    /// 合集标题
    pub title: String,
    /// 封面链接
    pub cover: String,
    /// 分类
    pub category: String,
    /// 章节列表，按页面顺序
    pub chapters: Vec<CollectionChapter>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CollectionChapter {
    /// 子漫画（章节）的真实aid
    pub id: i64,
    /// 章节标题
    pub title: String,
}

impl Collection {
    /// 从合集页解析详情。`chapter_ids` 由 wnacg_client 扫描得到，
    /// 为空说明这是普通漫画页，返回 None。
    pub fn from_html(html: &str, id: i64, chapter_ids: &[i64]) -> anyhow::Result<Option<Collection>> {
        if chapter_ids.is_empty() {
            return Ok(None);
        }

        let document = Html::parse_document(html);

        // 章节标题：列表模式下每话是一个带 data-chid 的 <a class="tagshow">
        let chapter_selector = Selector::parse(".sr_compact > a[data-chid]").to_anyhow()?;
        let chapter_titles: Vec<String> = document
            .select(&chapter_selector)
            .map(|a| a.text().collect::<String>().trim().to_string())
            .collect();
        let chapters: Vec<CollectionChapter> = chapter_ids
            .iter()
            .enumerate()
            .map(|(index, chapter_id)| {
                let title = chapter_titles
                    .get(index)
                    .cloned()
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| format!("第{}話", index + 1));
                CollectionChapter {
                    id: *chapter_id,
                    title,
                }
            })
            .collect();

        let title = document
            .select(&Selector::parse("#bodywrap.userwrap > h2").to_anyhow()?)
            .next()
            .map(|h2| h2.text().collect::<String>().trim().to_string())
            .unwrap_or_default();

        let cover = document
            .select(&Selector::parse(".asTBcell.uwthumb > img").to_anyhow()?)
            .next()
            .and_then(|img| img.attr("src"))
            .map(|src| format!("https://{}", src.trim_start_matches('/')))
            .unwrap_or_default();

        // 合集页第二个 label 是「章節：N 話」，第一个才是分類
        let category = document
            .select(&Selector::parse(".asTBcell.uwconn > label").to_anyhow()?)
            .next()
            .and_then(|label| label.text().next())
            .and_then(|text| text.strip_prefix("分類："))
            .unwrap_or("")
            .to_string();

        Ok(Some(Collection {
            id,
            title,
            cover,
            category,
            chapters,
        }))
    }
}
