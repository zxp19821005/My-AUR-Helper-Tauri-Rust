/**
 * redirect/mod.rs - HTTP 重定向版本检查器模块声明
 *
 * 功能：仅负责子模块声明与对外导出，不包含任何实现。
 *
 * 对外保持原 `checkers::redirect::RedirectChecker` 路径兼容，
 * 调用方（factory 等）无需改动 import。
 */
mod checker;
mod client;

pub use checker::RedirectChecker;
