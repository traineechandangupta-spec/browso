//! Lightweight built-in localization catalog (English, Hindi, Indonesian, Spanish).

#[derive(Debug, Clone, Copy)]
pub struct Strings {
    pub new_tab: &'static str,
    pub downloads: &'static str,
    pub settings: &'static str,
    pub history: &'static str,
    pub bookmarks: &'static str,
    pub notes: &'static str,
    pub passwords: &'static str,
    pub extensions: &'static str,
    pub memory: &'static str,
    pub translate: &'static str,
}

pub fn strings_for(lang: &str) -> Strings {
    match lang.to_ascii_lowercase().as_str() {
        "hi" => Strings {
            new_tab: "नया टैब",
            downloads: "डाउनलोड",
            settings: "सेटिंग्स",
            history: "इतिहास",
            bookmarks: "बुकमार्क",
            notes: "नोट्स",
            passwords: "पासवर्ड वॉल्ट",
            extensions: "एक्सटेंशन",
            memory: "मेमोरी मॉनिटर",
            translate: "अनुवाद",
        },
        "id" => Strings {
            new_tab: "Tab Baru",
            downloads: "Unduhan",
            settings: "Pengaturan",
            history: "Riwayat",
            bookmarks: "Bookmark",
            notes: "Catatan",
            passwords: "Brankas Sandi",
            extensions: "Ekstensi",
            memory: "Pemakaian Memori",
            translate: "Terjemahan",
        },
        "es" => Strings {
            new_tab: "Nueva Pestaña",
            downloads: "Descargas",
            settings: "Configuración",
            history: "Historial",
            bookmarks: "Marcadores",
            notes: "Notas",
            passwords: "Contraseñas",
            extensions: "Extensiones",
            memory: "Monitor de Memoria",
            translate: "Traducir",
        },
        _ => Strings {
            new_tab: "New Tab",
            downloads: "Downloads",
            settings: "Settings",
            history: "History",
            bookmarks: "Bookmarks",
            notes: "Notes",
            passwords: "Password Vault",
            extensions: "Extensions",
            memory: "Memory Monitor",
            translate: "Translate",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_supported_languages() {
        assert_eq!(strings_for("en").settings, "Settings");
        assert_eq!(strings_for("id").settings, "Pengaturan");
        assert_eq!(strings_for("es").downloads, "Descargas");
        assert_eq!(strings_for("unknown").history, "History");
    }
}
