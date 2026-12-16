pub const DEFAULT_BASE_DIR: &str = r"C:\Installers";

#[derive(Debug, Clone, Copy)]
pub enum InstallerKind {
    InnoSetup { merge_tasks: &'static str },
    WixMsi { location_prop: &'static str },
    #[allow(dead_code)]
    StandardSilent {
        dir_arg_prefix: Option<&'static str>,
        extra_args: &'static [&'static str],
    },
}

#[derive(Debug, Clone, Copy)]
pub struct AppSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub icon_svg: &'static str,
    #[allow(dead_code)]
    pub publisher: &'static str,
    pub category: &'static str,
    pub category_en: &'static str,
    pub description: &'static str,
    pub description_en: &'static str,
    pub winget_id: &'static str,
    pub default_custom_dir: &'static str,
    pub folder_leaf_name: &'static str,
    pub uninstall_reg_subkeys: &'static [&'static str],
    pub uninstall_name_prefixes: &'static [&'static str],
    pub standard_dirs: &'static [&'static str],
    pub exe_rel_path: &'static str,
    pub cli_shim_rel_paths: &'static [&'static str],
    pub cli_cmd: &'static str,
    pub package_json_rel_path: Option<&'static str>,
    pub dist_info_pkg: Option<(&'static [&'static str], &'static str)>,
    pub github_latest_asset: Option<(&'static str, &'static str)>,
    pub direct_download_urls: &'static [&'static str],
    pub installer_filename: &'static str,
    pub installer_kind: InstallerKind,
}

pub const APPS: &[AppSpec] = &[
    AppSpec {
        id: "vscode",
        name: "Visual Studio Code",
        icon_svg: include_str!("../assets/icons/vscode.svg"),
        publisher: "Microsoft",
        category: "Trình soạn thảo mã nguồn",
        category_en: "Code editor",
        description: "Tự động đăng ký biến môi trường PATH, liên kết tệp mã nguồn và thêm mục Open with Code vào menu chuột phải.",
        description_en: "Registers the PATH variable, file associations, and the Open with Code context-menu entries automatically.",
        winget_id: "Microsoft.VisualStudioCode",
        default_custom_dir: r"C:\Installers\Microsoft VS Code",
        folder_leaf_name: "Microsoft VS Code",
        uninstall_reg_subkeys: &[
            // User x64
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{771FD6B0-FA20-440A-A002-3B3BAC16DC50}_is1",
            // System x64
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{EA457B21-F73E-494C-ACAB-524FDE069978}_is1",
            // User ARM64
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{D628A17A-9713-46BF-8D57-E671B46A741E}_is1",
            // User x86
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{F8A2A208-72B3-4D61-95FC-8A65D340689B}_is1",
            // System x86
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{1287CAD5-7C8D-410D-88B9-0D1EE4A83FF2}_is1",
        ],
        uninstall_name_prefixes: &["Microsoft Visual Studio Code"],
        standard_dirs: &[
            r"C:\Installers\Microsoft VS Code",
            r"C:\Resources\Applications\Microsoft VS Code",
            r"%LOCALAPPDATA%\Programs\Microsoft VS Code",
            r"%ProgramFiles%\Microsoft VS Code",
            r"%ProgramFiles(x86)%\Microsoft VS Code",
        ],
        exe_rel_path: "Code.exe",
        cli_shim_rel_paths: &[r"bin\code.cmd", "code.cmd"],
        cli_cmd: "code.cmd",
        package_json_rel_path: Some(r"resources\app\package.json"),
        dist_info_pkg: None,
        github_latest_asset: None,
        direct_download_urls: &[
            "https://code.visualstudio.com/sha/download?build=stable&os=win32-x64-user",
            "https://update.code.visualstudio.com/latest/win32-x64-user/stable",
        ],
        installer_filename: "VSCodeUserSetup-x64.exe",
        installer_kind: InstallerKind::InnoSetup {
            merge_tasks: "!runcode,addcontextmenufiles,addcontextmenufolders,associatewithfiles,addtopath",
        },
    },
    AppSpec {
        id: "anki",
        name: "Anki",
        icon_svg: include_str!("../assets/icons/anki.svg"),
        publisher: "Ankitects",
        category: "Học tập & Ghi nhớ (Flashcard)",
        category_en: "Learning & memorization (flashcards)",
        description: "Phần mềm học từ vựng và ghi nhớ ngắt quãng (Spaced Repetition). Hỗ trợ gói thẻ .apkg, âm thanh, hình ảnh và đồng bộ AnkiWeb.",
        description_en: "Spaced-repetition flashcard app for vocabulary and memorization. Supports .apkg decks, audio, images, and AnkiWeb sync.",
        winget_id: "Anki.Anki",
        default_custom_dir: r"C:\Installers\Anki",
        folder_leaf_name: "Anki",
        uninstall_reg_subkeys: &[
            // Legacy NSIS & standard Anki keys
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Anki",
            // Current WiX MSI x64 ProductCodes
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{2814AA46-8475-4B5A-B9EB-47359B66EA3E}",
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{0ECBD30F-8742-49FB-B29C-7C437FD4472F}",
        ],
        uninstall_name_prefixes: &["Anki"],
        standard_dirs: &[
            r"C:\Installers\Anki",
            r"C:\Resources\Applications\Anki",
            r"%LOCALAPPDATA%\Programs\Anki",
            r"%ProgramFiles%\Anki",
            r"%ProgramFiles(x86)%\Anki",
        ],
        exe_rel_path: "anki.exe",
        cli_shim_rel_paths: &[],
        cli_cmd: "anki.exe",
        package_json_rel_path: None,
        dist_info_pkg: Some((&["app", "app_packages"], "anki")),
        github_latest_asset: Some((
            "https://api.github.com/repos/ankitects/anki/releases/latest",
            "-win-x64.msi",
        )),
        direct_download_urls: &[
            "https://github.com/ankitects/anki/releases/download/26.11/anki-26.11-win-x64.msi",
        ],
        installer_filename: "AnkiSetup-x64.msi",
        installer_kind: InstallerKind::WixMsi {
            location_prop: "INSTALLFOLDER",
        },
    },
];
