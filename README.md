# wnacg-downloader（含书架脚本）

> 本地盘点说明 · 生成于 2026-12-11 · 分类：**自研主力**


## 简介

绅士漫画「下载 → 本地整理 → 入库 ehem 漫画库 → 标签同步」一条龙（基于开源 lanyeeee/wnacg-downloader，fork 到 mayako21126）。站端：userscript/wnacg-last-shelf.user.js 详情页一键加入「上次」书架、书架管理页一键重建分类（删→建同名→自动同步新 ID、无确认）、自动记忆上次书架、Alt+S 快捷键。下载器：走「我的书架」分页并发拉取、合集页展开多个子作品任务、卡片先看详情。本地定制（大部分已改源码、exe 未重打、真实库未执行）：organizer.rs 按作者一键整理（author_map 729 条、cos 归类）；db_sync.rs 同步 exhentai-manga-manager 双库（database.sqlite + metadata.sqlite）；library_move.rs 入库并生成 webp 封面；tag_match.rs + tag_map 44073 条做 ehem 标签翻译与补写。

## 技术栈 / 关键词

`Tauri` · `Rust` · `Vue3` · `漫画` · `油猴` · `本地整理` · `标签同步`

## 本地路径

`D:\tool\git\wnacg-download\wnacg-downloader`

## 脚本入口

| 脚本 | 用途 |
| --- | --- |
| `userscript\wnacg-last-shelf.user.js` | 油猴脚本：书架归类 |

这些脚本的快捷方式索引在 `D:\tool\git\index\脚本索引\wnacg-downloader`（不改动原文件）。

## 在线链接

https://github.com/lanyeeee/wnacg-downloader

---

由 `index/catalog_data.py` 生成 · 目录工具见 `index/项目目录.exe`
