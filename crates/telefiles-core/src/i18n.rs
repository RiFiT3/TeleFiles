use serde::{Deserialize, Serialize};

/// The 8 supported languages matching Teldra's localization coverage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Language {
    #[default]
    #[serde(rename = "en")]
    En,
    #[serde(rename = "pt")]
    Pt,
    #[serde(rename = "pt-BR")]
    PtBr,
    #[serde(rename = "es")]
    Es,
    #[serde(rename = "it")]
    It,
    #[serde(rename = "id")]
    Id,
    #[serde(rename = "ru")]
    Ru,
    #[serde(rename = "zh")]
    Zh,
}

impl Language {
    pub const ALL: &'static [Language] = &[
        Language::En,
        Language::Pt,
        Language::PtBr,
        Language::Es,
        Language::It,
        Language::Id,
        Language::Ru,
        Language::Zh,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Pt => "pt",
            Self::PtBr => "pt-BR",
            Self::Es => "es",
            Self::It => "it",
            Self::Id => "id",
            Self::Ru => "ru",
            Self::Zh => "zh",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Pt => "Português (PT)",
            Self::PtBr => "Português (BR)",
            Self::Es => "Español",
            Self::It => "Italiano",
            Self::Id => "Bahasa Indonesia",
            Self::Ru => "Русский",
            Self::Zh => "简体中文",
        }
    }

    pub fn from_locale_tag(tag: &str) -> Self {
        let lower = tag.trim().to_ascii_lowercase();
        if lower.starts_with("pt-br") || lower.starts_with("pt_br") {
            return Self::PtBr;
        }
        let prefix = lower.split(['-', '_', '.']).next().unwrap_or("");
        match prefix {
            "pt" => Self::Pt,
            "es" => Self::Es,
            "it" => Self::It,
            "id" | "in" => Self::Id,
            "ru" => Self::Ru,
            "zh" => Self::Zh,
            _ => Self::En,
        }
    }

    pub fn detect_system() -> Self {
        for var in ["TELEFILES_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(var)
                && !val.trim().is_empty()
                && !val.eq_ignore_ascii_case("C")
                && !val.eq_ignore_ascii_case("POSIX")
            {
                return Self::from_locale_tag(&val);
            }
        }
        Self::En
    }
}

impl std::fmt::Display for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.display_name())
    }
}

/// Core UI localization catalog covering primary navigation, actions, and states in all 8 languages.
pub struct Strings {
    pub drives: &'static str,
    pub favorites: &'static str,
    pub offline: &'static str,
    pub trash: &'static str,
    pub transfers: &'static str,
    pub folder_sync: &'static str,
    pub encryption: &'static str,
    pub settings: &'static str,
    pub upload: &'static str,
    pub new_folder: &'static str,
    pub refresh: &'static str,
    pub search_placeholder: &'static str,
    pub details_view: &'static str,
    pub thumbnails_view: &'static str,
    pub icons_view: &'static str,
    pub name: &'static str,
    pub size: &'static str,
    pub modified: &'static str,
    pub kind: &'static str,
    pub empty_folder: &'static str,
    pub disconnected: &'static str,
    pub connect_accounts: &'static str,
    pub download: &'static str,
    pub rename: &'static str,
    pub move_to_trash: &'static str,
    pub restore: &'static str,
    pub cancel: &'static str,
    pub save: &'static str,
    pub retry: &'static str,
    pub preview_changes: &'static str,
    pub clear_cache: &'static str,
    pub history: &'static str,
    pub active: &'static str,
    pub loading: &'static str,
}

impl Language {
    pub fn strings(self) -> Strings {
        match self {
            Self::En => Strings {
                drives: "Drives",
                favorites: "Favorites",
                offline: "Offline Files",
                trash: "Recycle Bin",
                transfers: "Transfers",
                folder_sync: "Folder Sync",
                encryption: "Encryption",
                settings: "Settings",
                upload: "Upload",
                new_folder: "New Folder",
                refresh: "Refresh",
                search_placeholder: "Search files and folders…",
                details_view: "Details",
                thumbnails_view: "Thumbnails",
                icons_view: "Icons",
                name: "Name",
                size: "Size",
                modified: "Modified",
                kind: "Type",
                empty_folder: "This folder is empty.",
                disconnected: "Not connected",
                connect_accounts: "Connect Accounts",
                download: "Download",
                rename: "Rename",
                move_to_trash: "Move to Trash",
                restore: "Restore",
                cancel: "Cancel",
                save: "Save",
                retry: "Retry",
                preview_changes: "Preview Changes",
                clear_cache: "Clear Read Cache",
                history: "History",
                active: "Active",
                loading: "Loading…",
            },
            Self::Pt => Strings {
                drives: "Discos",
                favorites: "Favoritos",
                offline: "Ficheiros Offline",
                trash: "Reciclagem",
                transfers: "Transferências",
                folder_sync: "Sincronizar Pastas",
                encryption: "Encriptação",
                settings: "Definições",
                upload: "Enviar",
                new_folder: "Nova Pasta",
                refresh: "Atualizar",
                search_placeholder: "Pesquisar ficheiros e pastas…",
                details_view: "Detalhes",
                thumbnails_view: "Miniaturas",
                icons_view: "Ícones",
                name: "Nome",
                size: "Tamanho",
                modified: "Modificado",
                kind: "Tipo",
                empty_folder: "Esta pasta está vazia.",
                disconnected: "Sem ligação",
                connect_accounts: "Ligar Contas",
                download: "Descarregar",
                rename: "Renomear",
                move_to_trash: "Mover p/ Lixo",
                restore: "Restaurar",
                cancel: "Cancelar",
                save: "Guardar",
                retry: "Tentar novamente",
                preview_changes: "Pré-visualizar",
                clear_cache: "Limpar Cache",
                history: "Histórico",
                active: "Ativas",
                loading: "A carregar…",
            },
            Self::PtBr => Strings {
                drives: "Discos",
                favorites: "Favoritos",
                offline: "Arquivos Offline",
                trash: "Lixeira",
                transfers: "Transferências",
                folder_sync: "Sincronizar Pastas",
                encryption: "Criptografia",
                settings: "Configurações",
                upload: "Enviar",
                new_folder: "Nova Pasta",
                refresh: "Atualizar",
                search_placeholder: "Buscar arquivos e pastas…",
                details_view: "Detalhes",
                thumbnails_view: "Miniaturas",
                icons_view: "Ícones",
                name: "Nome",
                size: "Tamanho",
                modified: "Modificado",
                kind: "Tipo",
                empty_folder: "Esta pasta está vazia.",
                disconnected: "Desconectado",
                connect_accounts: "Conectar Contas",
                download: "Baixar",
                rename: "Renomear",
                move_to_trash: "Mover p/ Lixeira",
                restore: "Restaurar",
                cancel: "Cancelar",
                save: "Salvar",
                retry: "Tentar novamente",
                preview_changes: "Visualizar Alterações",
                clear_cache: "Limpar Cache",
                history: "Histórico",
                active: "Ativas",
                loading: "Carregando…",
            },
            Self::Es => Strings {
                drives: "Unidades",
                favorites: "Favoritos",
                offline: "Sin conexión",
                trash: "Papelera",
                transfers: "Transferencias",
                folder_sync: "Sincronizar",
                encryption: "Cifrado",
                settings: "Ajustes",
                upload: "Subir",
                new_folder: "Nueva carpeta",
                refresh: "Actualizar",
                search_placeholder: "Buscar archivos y carpetas…",
                details_view: "Detalles",
                thumbnails_view: "Miniaturas",
                icons_view: "Iconos",
                name: "Nombre",
                size: "Tamaño",
                modified: "Modificado",
                kind: "Tipo",
                empty_folder: "Esta carpeta está vacía.",
                disconnected: "Desconectado",
                connect_accounts: "Conectar cuentas",
                download: "Descargar",
                rename: "Renombrar",
                move_to_trash: "A la papelera",
                restore: "Restaurar",
                cancel: "Cancelar",
                save: "Guardar",
                retry: "Reintentar",
                preview_changes: "Vista previa",
                clear_cache: "Limpiar caché",
                history: "Historial",
                active: "Activas",
                loading: "Cargando…",
            },
            Self::It => Strings {
                drives: "Unità",
                favorites: "Preferiti",
                offline: "File offline",
                trash: "Cestino",
                transfers: "Trasferimenti",
                folder_sync: "Sincronizzazione",
                encryption: "Crittografia",
                settings: "Impostazioni",
                upload: "Carica",
                new_folder: "Nuova cartella",
                refresh: "Aggiorna",
                search_placeholder: "Cerca file e cartelle…",
                details_view: "Dettagli",
                thumbnails_view: "Miniature",
                icons_view: "Icone",
                name: "Nome",
                size: "Dimensione",
                modified: "Modificato",
                kind: "Tipo",
                empty_folder: "Questa cartella è vuota.",
                disconnected: "Disconnesso",
                connect_accounts: "Collega account",
                download: "Scarica",
                rename: "Rinomina",
                move_to_trash: "Nel cestino",
                restore: "Ripristina",
                cancel: "Annulla",
                save: "Salva",
                retry: "Riprova",
                preview_changes: "Anteprima",
                clear_cache: "Svuota cache",
                history: "Cronologia",
                active: "Attive",
                loading: "Caricamento…",
            },
            Self::Id => Strings {
                drives: "Drive",
                favorites: "Favorit",
                offline: "File Offline",
                trash: "Sampah",
                transfers: "Transfer",
                folder_sync: "Sinkron Folder",
                encryption: "Enkripsi",
                settings: "Pengaturan",
                upload: "Unggah",
                new_folder: "Folder Baru",
                refresh: "Segarkan",
                search_placeholder: "Cari file dan folder…",
                details_view: "Detail",
                thumbnails_view: "Miniatur",
                icons_view: "Ikon",
                name: "Nama",
                size: "Ukuran",
                modified: "Diubah",
                kind: "Tipe",
                empty_folder: "Folder ini kosong.",
                disconnected: "Terputus",
                connect_accounts: "Hubungkan Akun",
                download: "Unduh",
                rename: "Ubah Nama",
                move_to_trash: "Pindah ke Sampah",
                restore: "Pulihkan",
                cancel: "Batal",
                save: "Simpan",
                retry: "Coba Lagi",
                preview_changes: "Pratinjau",
                clear_cache: "Bersihkan Cache",
                history: "Riwayat",
                active: "Aktif",
                loading: "Memuat…",
            },
            Self::Ru => Strings {
                drives: "Диски",
                favorites: "Избранное",
                offline: "Офлайн-файлы",
                trash: "Корзина",
                transfers: "Передачи",
                folder_sync: "Синхронизация",
                encryption: "Шифрование",
                settings: "Настройки",
                upload: "Загрузить",
                new_folder: "Новая папка",
                refresh: "Обновить",
                search_placeholder: "Поиск файлов и папок…",
                details_view: "Таблица",
                thumbnails_view: "Эскизы",
                icons_view: "Значки",
                name: "Имя",
                size: "Размер",
                modified: "Изменён",
                kind: "Тип",
                empty_folder: "Эта папка пуста.",
                disconnected: "Не подключено",
                connect_accounts: "Подключить аккаунты",
                download: "Скачать",
                rename: "Переименовать",
                move_to_trash: "В корзину",
                restore: "Восстановить",
                cancel: "Отмена",
                save: "Сохранить",
                retry: "Повторить",
                preview_changes: "Предпросмотр",
                clear_cache: "Очистить кэш",
                history: "История",
                active: "Активные",
                loading: "Загрузка…",
            },
            Self::Zh => Strings {
                drives: "云盘",
                favorites: "收藏夹",
                offline: "离线文件",
                trash: "回收站",
                transfers: "传输列表",
                folder_sync: "文件夹同步",
                encryption: "加密管理",
                settings: "设置",
                upload: "上传",
                new_folder: "新建文件夹",
                refresh: "刷新",
                search_placeholder: "搜索文件和文件夹…",
                details_view: "详情",
                thumbnails_view: "缩略图",
                icons_view: "图标",
                name: "名称",
                size: "大小",
                modified: "修改时间",
                kind: "类型",
                empty_folder: "此文件夹为空。",
                disconnected: "未连接",
                connect_accounts: "连接账户",
                download: "下载",
                rename: "重命名",
                move_to_trash: "移至回收站",
                restore: "恢复",
                cancel: "取消",
                save: "保存",
                retry: "重试",
                preview_changes: "预览更改",
                clear_cache: "清理缓存",
                history: "历史记录",
                active: "进行中",
                loading: "正在加载…",
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_detection_handles_variants() {
        assert_eq!(Language::from_locale_tag("pt_BR.UTF-8"), Language::PtBr);
        assert_eq!(Language::from_locale_tag("pt_PT.UTF-8"), Language::Pt);
        assert_eq!(Language::from_locale_tag("zh-CN"), Language::Zh);
        assert_eq!(Language::from_locale_tag("in_ID"), Language::Id);
        assert_eq!(Language::from_locale_tag("fr_FR"), Language::En);
    }
}
