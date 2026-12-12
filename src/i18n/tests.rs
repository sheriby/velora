#[cfg(test)]
mod tests {
    use super::super::{I18nLanguagePack, I18nManager, I18nStrings, language_id_for_locale_preferences};
    use crate::config::VeloraConfigDirs;
    use crate::theme::ThemeManager;

    #[test]
    fn built_in_chinese_strings_are_utf8() {
        let strings = I18nStrings::zh_cn();
        assert_eq!(strings.menu_file, "文件");
        assert_eq!(strings.menu_export, "导出");
        assert_eq!(strings.menu_language, "语言");
        assert_eq!(strings.save_failed_title, "保存失败");
        assert_eq!(strings.export_failed_title, "导出失败");
        assert_eq!(strings.view_mode_switch_to_source, "切换到源码");
        assert!(strings.source_mode_fallback_message.contains("保留原文"));
        assert_eq!(strings.context_menu_insert, "插入");
        assert_eq!(strings.table_insert_title, "插入表格");
        assert_eq!(strings.image_loading_without_alt, "正在加载图片...");
        assert_eq!(
            strings.help_check_updates_message,
            "正在检查 Velora 的最新版本…"
        );
        assert_eq!(strings.update_open_release, "前往下载");
        assert_eq!(strings.help_about_github_label, "项目仓库");
        assert_eq!(
            strings.help_about_star_message,
            "第三方来源与许可信息见项目文档。"
        );
    }

    #[test]
    fn manager_switches_builtin_languages() {
        let mut manager = I18nManager::default();
        assert_eq!(manager.current_language_id(), "en-US");
        assert_eq!(manager.strings().menu_file, "File");
        assert_eq!(manager.strings().menu_export, "Export");

        assert!(manager.set_language_by_id("zh-CN"));
        assert_eq!(manager.current_language_id(), "zh-CN");
        assert_eq!(manager.strings().menu_file, "文件");
        assert_eq!(manager.strings().menu_export, "导出");
        assert!(!manager.set_language_by_id("zh-CN"));
        assert!(!manager.set_language_by_id("missing"));
    }

    #[test]
    fn language_catalog_contains_chinese_and_english() {
        let manager = I18nManager::default();
        let ids = manager
            .available_languages()
            .iter()
            .map(|entry| (entry.id.as_str(), entry.name.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(ids, vec![("zh-CN", "简体中文"), ("en-US", "English")]);
    }

    #[test]
    fn manager_can_be_constructed_with_known_language() {
        let manager = I18nManager::new_with_language_id("zh-CN");
        assert_eq!(manager.current_language_id(), "zh-CN");
        assert_eq!(manager.strings().menu_file, "文件");

        let fallback = I18nManager::new_with_language_id("missing");
        assert_eq!(fallback.current_language_id(), "en-US");
        assert_eq!(fallback.strings().menu_file, "File");
    }

    #[test]
    fn theme_switch_does_not_modify_selected_language() {
        let mut theme_manager = ThemeManager::default();
        let mut i18n_manager = I18nManager::new_with_language_id("zh-CN");

        assert!(theme_manager.set_theme_by_id("velora-dark"));
        assert!(!i18n_manager.set_language_by_id("missing"));

        assert_eq!(theme_manager.current_theme_id(), "velora-dark");
        assert_eq!(i18n_manager.current_language_id(), "zh-CN");
        assert_eq!(i18n_manager.strings().menu_file, "文件");
    }

    #[test]
    fn locale_preferences_map_to_builtin_languages() {
        assert_eq!(language_id_for_locale_preferences(["zh-CN"]), "zh-CN");
        assert_eq!(language_id_for_locale_preferences(["zh-HK"]), "zh-CN");
        assert_eq!(language_id_for_locale_preferences(["zh-Hant-TW"]), "zh-CN");
        assert_eq!(language_id_for_locale_preferences(["zh_SG.UTF-8"]), "zh-CN");
        assert_eq!(language_id_for_locale_preferences(["en-US"]), "en-US");
        assert_eq!(language_id_for_locale_preferences(["en_GB.UTF-8"]), "en-US");
        assert_eq!(
            language_id_for_locale_preferences(["fr-FR", "zh-CN"]),
            "zh-CN"
        );
        assert_eq!(
            language_id_for_locale_preferences(Vec::<&str>::new()),
            "en-US"
        );
        assert_eq!(language_id_for_locale_preferences(["fr-FR"]), "en-US");
        assert_eq!(language_id_for_locale_preferences(["!!!"]), "en-US");
    }

    #[test]
    fn imports_jsonc_language_pack_and_persists_normalized_json() {
        let root = std::env::temp_dir().join(format!("velora-i18n-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("temp root should be created");
        let source = root.join("language.jsonc");
        std::fs::write(
            &source,
            r#"{
                // Required metadata.
                "id": "ja-JP",
                "name": "日本語",
                "author": "",
                "strings": {
                    "menu_file": "ファイル",
                    "menu_export": ""
                }
            }"#,
        )
        .expect("language config should be written");

        let dirs = VeloraConfigDirs::from_root(&root);
        let mut manager = I18nManager::default();
        let imported_id = manager
            .import_language_config_with_dirs(&source, &dirs)
            .expect("language config should import");

        assert_eq!(imported_id, "ja-JP");
        assert_eq!(manager.current_language_id(), "ja-JP");
        assert_eq!(manager.strings().menu_file, "ファイル");
        assert_eq!(manager.strings().menu_export, "Export");
        assert!(
            manager
                .available_languages()
                .iter()
                .any(|entry| entry.id == "ja-JP" && entry.name == "日本語")
        );

        let normalized = std::fs::read_to_string(dirs.languages_dir().join("ja-JP.json"))
            .expect("normalized language config should exist");
        assert!(normalized.contains("\"menu_file\": \"ファイル\""));
        assert!(!normalized.contains("menu_export"));
        assert!(!normalized.contains("author"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loads_language_pack_dropped_into_user_directory() {
        // roadmap H4：用户目录中直接放置的语言包在启动/初始化时被加载并生效。
        let root = std::env::temp_dir().join(format!("velora-i18n-{}", uuid::Uuid::new_v4()));
        let dirs = VeloraConfigDirs::from_root(&root);
        std::fs::create_dir_all(dirs.languages_dir()).expect("languages dir should exist");
        std::fs::write(
            dirs.languages_dir().join("ko-KR.json"),
            r#"{
                "id": "ko-KR",
                "name": "한국어",
                "strings": { "menu_file": "파일" }
            }"#,
        )
        .expect("language pack should be written");

        let mut manager = I18nManager::default();
        manager
            .load_custom_languages_from_dirs(&dirs)
            .expect("user language dir should load");
        assert!(
            manager
                .available_languages()
                .iter()
                .any(|entry| entry.id == "ko-KR" && entry.name == "한국어")
        );
        assert!(manager.set_language_by_id("ko-KR"));
        assert_eq!(manager.strings().menu_file, "파일");
        // 未覆盖的字符串回退到英文默认值。
        assert_eq!(manager.strings().menu_export, "Export");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn importing_a_conflicting_language_filename_preserves_the_installed_pack() {
        let root = std::env::temp_dir().join(format!("velora-i18n-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let dirs = VeloraConfigDirs::from_root(&root);
        let path = root.join("import.json");
        let mut manager = I18nManager::default();
        std::fs::write(&path, r#"{"id":"sample","name":"初版"}"#).unwrap();
        manager.import_language_config_with_dirs(&path, &dirs).unwrap();
        let installed = dirs.languages_dir().join("sample.json");
        let original = std::fs::read(&installed).unwrap();
        std::fs::write(&path, r#"{"id":"_sample","name":"另一份"}"#).unwrap();
        let result = manager.import_language_config_with_dirs(&path, &dirs);
        assert_eq!(std::fs::read(&installed).unwrap(), original, "不同语言不能覆盖已安装文件");
        assert!(result.is_err());
        assert_eq!(manager.current_language_id(), "sample");
        std::fs::write(&path, r#"{"id":"sample","name":"修订版"}"#).unwrap();
        manager.import_language_config_with_dirs(&path, &dirs).unwrap();
        assert!(std::fs::read_to_string(installed).unwrap().contains("修订版"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn custom_language_cannot_override_builtin_language_id() {
        let root = std::env::temp_dir().join(format!("velora-i18n-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("temp root should be created");
        let source = root.join("language.json");
        std::fs::write(
            &source,
            r#"{
                "id": "en-US",
                "name": "Override",
                "strings": { "menu_file": "Override" }
            }"#,
        )
        .expect("language config should be written");

        let dirs = VeloraConfigDirs::from_root(&root);
        let mut manager = I18nManager::default();
        let err = manager
            .import_language_config_with_dirs(&source, &dirs)
            .expect_err("built-in language ids should be rejected");
        assert!(err.to_string().contains("built-in language"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn language_pack_json_falls_back_for_missing_strings() {
        let pack = I18nLanguagePack::from_json(
            r#"{
                "id": "zh-CN",
                "name": "简体中文",
                "strings": {
                    "menu_file": "文件菜单",
                    "unsaved_changes_hint": "legacy hint",
                    "drop_replace_hint": "legacy hint",
                    "unknown_field": "ignored"
                }
            }"#,
        )
        .expect("language pack should load");

        assert_eq!(pack.id, "zh-CN");
        assert_eq!(pack.name, "简体中文");
        assert_eq!(pack.strings.menu_file, "文件菜单");
        // 本轮新增的键在旧语言包里缺省时，必须回退到内置默认而不是留空。
        assert_eq!(pack.strings.insert_formula, "公式编辑器");
        assert_eq!(pack.strings.formula_editor_hint, "Enter 换行 · Esc 取消 · ⌘Enter 应用");
        assert_eq!(
            pack.strings.formula_editor_preview_empty,
            "在下方输入公式，这里实时预览。"
        );
        assert_eq!(pack.strings.formula_editor_apply, "应用到公式");
        assert_eq!(pack.strings.latex_category_structures, "结构");
        assert_eq!(pack.strings.menu_export, "导出");
        assert_eq!(pack.strings.info_dialog_ok, "确定");
        assert_eq!(pack.strings.update_open_release, "前往下载");
        assert_eq!(pack.strings.help_about_github_label, "项目仓库");
        assert_eq!(
            pack.strings.help_about_star_message,
            "第三方来源与许可信息见项目文档。"
        );
    }

    #[test]
    fn unknown_language_pack_falls_back_to_english_strings() {
        let pack = I18nLanguagePack::from_json(
            r#"{
                "id": "fr-FR",
                "strings": {
                    "menu_file": "Fichier"
                }
            }"#,
        )
        .expect("language pack should load");

        assert_eq!(pack.id, "fr-FR");
        assert_eq!(pack.name, "fr-FR");
        assert_eq!(pack.strings.menu_file, "Fichier");
        assert_eq!(pack.strings.menu_export, "Export");
        assert_eq!(pack.strings.info_dialog_ok, "OK");
        assert_eq!(pack.strings.update_open_release, "Open Releases");
        assert_eq!(pack.strings.menu_open_recent_file, "Open Recent");
        assert_eq!(
            pack.strings.menu_no_recent_files,
            "No Recent Files or Folders"
        );
        assert_eq!(
            pack.strings.recent_file_missing_title,
            "Recent File Missing"
        );
        assert_eq!(pack.strings.help_about_github_label, "Project repository");
        assert_eq!(
            pack.strings.help_about_star_message,
            "Third-party sources and licenses are documented in the project."
        );
    }

    #[test]
    fn every_registered_key_exists_and_is_non_empty_in_both_builtin_languages() {
        // 守护:i18n 五处(strings/zh/en/de/de_impl/keys)任何一处漏改,
        // 这里先红。键非空是硬要求——空串会渲染成空白 UI。
        use serde_json::Value;
        for (language_id, strings) in [
            ("zh-CN", I18nStrings::zh_cn()),
            ("en-US", I18nStrings::en_us()),
        ] {
            let serialized = serde_json::to_value(&strings).expect("strings serialize");
            let Value::Object(map) = serialized else {
                panic!("strings should serialize to an object");
            };
            for key in super::super::keys::I18N_STRING_KEYS {
                let value = map
                    .get(*key)
                    .unwrap_or_else(|| panic!("{language_id} 缺少键 {key}"));
                let text = value
                    .as_str()
                    .unwrap_or_else(|| panic!("{language_id} 的键 {key} 不是字符串"));
                assert!(!text.trim().is_empty(), "{language_id} 的键 {key} 为空");
            }
        }
    }
}

/// 文案 key 有三张平行表：`keys.rs:I18N_STRING_KEYS`（自定义语言包的白名单
/// 过滤）、`strings.rs:I18nStrings`（运行时结构）、`de.rs:I18nStringsDe`
/// （包解析结构）。三表靠人肉保持全等；白名单漏一条，自定义语言包的该键在
/// `custom_language_pack_from_value` 里被静默剔除；De 结构漏一个字段，serde
/// 静默丢弃后落回内置文案。此测试双向钉住（评审 v0.2.6 维度一建议 11）。
#[test]
fn string_key_whitelist_matches_string_structs_both_ways() {
    use std::collections::BTreeSet;
    use super::{I18nLanguagePack, I18nStrings};

    // 1) I18nStrings 的字段集与白名单互为子集（序列化读出全部字段名）。
    let value = serde_json::to_value(I18nStrings::zh_cn()).expect("I18nStrings 可序列化");
    let fields: BTreeSet<&str> = value
        .as_object()
        .expect("strings 序列化为对象")
        .keys()
        .map(String::as_str)
        .collect();
    let whitelist: BTreeSet<&str> = super::keys::I18N_STRING_KEYS
        .iter()
        .copied()
        .collect();
    let struct_only: Vec<_> = fields.difference(&whitelist).collect();
    let whitelist_only: Vec<_> = whitelist.difference(&fields).collect();
    assert!(
        struct_only.is_empty(),
        "I18nStrings 有字段不在白名单（自定义包会静默剔除该键）: {struct_only:?}"
    );
    assert!(
        whitelist_only.is_empty(),
        "白名单有键不是 I18nStrings 字段: {whitelist_only:?}"
    );

    // 2) 白名单里的每个键都能从自定义语言包解出：全部塞进哨兵值解析再回读，
    //    De 结构（或白名单）漏掉的键会落回内置文案、读不到哨兵。
    let sentinel = "__velora_sentinel__";
    let strings_object: serde_json::Map<String, serde_json::Value> = super::keys::I18N_STRING_KEYS
        .iter()
        .map(|key| (key.to_string(), serde_json::Value::String(sentinel.to_string())))
        .collect();
    let pack_json = serde_json::json!({
        "id": "xx-TEST",
        "name": "Test",
        "strings": strings_object,
    });
    let pack =
        I18nLanguagePack::from_json(&pack_json.to_string()).expect("语言包应能整体解析");
    let read_back =
        serde_json::to_value(&pack.strings).expect("回读 I18nStrings 应可序列化");
    for (key, value) in read_back.as_object().expect("回读对象") {
        assert_eq!(
            value.as_str(),
            Some(sentinel),
            "键 {key} 没有从自定义语言包落到运行时字符串（De 结构或白名单漏了它）"
        );
    }
}
