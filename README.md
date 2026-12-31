# My-AUR-Helper（已归档 / Archived）

> **本仓库已归档，不再维护。**
> 项目正在使用 **Go + MyGo（原生 UI）** 全量重写，新仓库地址：
> **https://github.com/zxp19821005/My-AUR-Helper**
>
> This repository is archived and read-only. The project is being rewritten in Go with MyGo native UI at https://github.com/zxp19821005/My-AUR-Helper .

## 归档说明

这里是旧版实现，技术栈为 **Tauri v2 + Rust + Vue 3 + TypeScript + SQLite**，最后基线提交 `fc34e90`。

旧版积累的领域规范已沉淀为新仓库的迁移基线：

- `docs/MIGRATION_SPEC.md`：数据库 schema、字段语义、checker 矩阵、GitHub GraphQL 约束、tags 缓存、AUR 同步链路、88 个命令清单、移植顺序与验收指标
- `docs/TEST_SEMANTICS.md`：167 个单元测试逐条锁定的行为语义与 Go 断言要点

新项目（Go + MyGo，仅面向 Arch Linux 的个人应用）将沿用旧库路径 `~/.config/com.zxp19821005.aur-helper/my_aur_helper.db`，并保证 schema 兼容。

## 旧版功能概览

- AUR 软件包搜索、安装、更新、卸载
- 多上游版本检查（GitHub / Gitee / GitLab / HTTP / 网页 / 手动）
- GitHub GraphQL 批量检查与 tags 缓存
- 本地备份管理、缓存管理与去重
- 代理配置与测试
