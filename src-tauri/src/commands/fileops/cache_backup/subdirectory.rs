/**
 * cache_backup/subdirectory.rs - 备份缓存包到指定子目录
 *
 * 不检查备份表是否存在，直接复制到指定子目录并插入备份记录。
 */
use log::info;
use tauri::State;

use crate::commands::fileops::backup_dedup::parse_pkg_filename;
use crate::commands::fileops::cache_dirs::{
    extract_pkgname_from_cache, find_cache_file, get_cache_dirs,
};
use crate::errors::AppResult;
use crate::models::BackupSoftware;
use crate::AppState;

/// 将缓存包备份到指定子目录
///
/// 不检查备份表是否存在，直接复制到指定子目录并插入备份记录。
///
/// 安全修复 (R1): 在写入前校验 backup_path 和 subdirectory，防止路径穿越
#[tauri::command]
#[specta::specta]
pub async fn backup_cache_to_subdirectory(
    state: State<'_, AppState>,
    filenames: Vec<String>,
    backup_path: String,
    subdirectory: String,
) -> AppResult<(usize, Vec<String>)> {
    info!(
        "[缓存备份] 开始备份 {} 个缓存包到子目录 {}",
        filenames.len(),
        subdirectory
    );

    // 安全修复 (R1): 校验备份路径和子目录，防止路径穿越
    let backup_root = {
        let db = state.db.lock().map_err(|e| {
            crate::errors::AppError::DatabaseError(format!("获取数据库锁失败: {}", e))
        })?;
        std::path::PathBuf::from(crate::commands::sysops::backup_install::read_backup_dir(
            &db,
        ))
    };
    let target_dir = crate::commands::sysops::backup_install::validate_backup_path(
        &backup_path,
        &subdirectory,
        &backup_root,
    )?;

    let mut success_count = 0;
    let mut errors = Vec::new();

    // 获取启用的缓存目录
    let cache_dirs = {
        let db = state.db.lock().map_err(|e| {
            crate::errors::AppError::DatabaseError(format!("获取数据库锁失败: {}", e))
        })?;
        get_cache_dirs(&db)?
    };

    // 使用校验后的 target_dir（已 canonicalize）
    if let Err(e) = tokio::fs::create_dir_all(&target_dir).await {
        return Err(crate::errors::AppError::FileOperation(format!(
            "创建目录失败: {}",
            e
        )));
    }

    for filename in &filenames {
        // 找到缓存文件的实际路径
        let cache_file_path = find_cache_file(filename, &cache_dirs).await;
        match cache_file_path {
            Some(src_path) => {
                let target_file = target_dir.join(filename);

                // 复制文件
                match tokio::fs::copy(&src_path, &target_file).await {
                    Ok(_) => {
                        // 插入备份记录：版本字段必须从文件名解析，
                        // 否则列表会显示空 epoch / 版本 / 架构（历史缺陷），
                        // 且带 epoch 的包（如 linuxqq-5:3.2.36_55123-1）无法参与版本比较
                        let parsed = parse_pkg_filename(filename).unwrap_or_else(|| {
                            let name = extract_pkgname_from_cache(filename).unwrap_or_default();
                            (name, 0, String::new(), String::new(), String::new())
                        });
                        let (name, epoch, pkgver, pkgrel, arch) = parsed;
                        let bs = BackupSoftware {
                            id: None,
                            name,
                            filename: filename.clone(),
                            epoch,
                            pkgver,
                            pkgrel,
                            arch,
                            subdirectory: if subdirectory.is_empty() {
                                None
                            } else {
                                Some(subdirectory.clone())
                            },
                            full_path: target_file.to_string_lossy().to_string(),
                        };
                        let db = state.db.lock().map_err(|e| {
                            crate::errors::AppError::DatabaseError(format!(
                                "获取数据库锁失败: {}",
                                e
                            ))
                        })?;
                        // 同一文件重复备份时刷新原记录，避免产生重复行
                        match db.get_backup_software_by_filename(filename) {
                            Ok(Some(existing)) => {
                                if let Some(id) = existing.id {
                                    db.refresh_backup_software_parsed(id, &bs)?;
                                }
                            }
                            _ => {
                                db.insert_backup_software(&bs)?;
                            }
                        }
                        success_count += 1;
                        info!("[缓存备份] 已备份 {} 到 {}", filename, target_dir.display());
                    }
                    Err(e) => {
                        errors.push(format!("复制文件失败 {}: {}", filename, e));
                    }
                }
            }
            None => {
                errors.push(format!("缓存文件不存在: {}", filename));
            }
        }
    }

    info!(
        "[缓存备份] 完成: 成功 {} 个, 失败 {} 个",
        success_count,
        errors.len()
    );
    Ok((success_count, errors))
}
