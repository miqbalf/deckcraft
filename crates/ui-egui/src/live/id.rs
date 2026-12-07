//! Bahasa Indonesia for the live lines, until DeckCraft takes the craft-i18n catalogues whole.
//! The same rows are in craft-i18n `locales/id/deckcraft.tsv` (lane D1), which stays the source:
//! a translator changes them there, and this table follows.

/// (English key, Indonesian).
pub(super) const ID: &[(&str, &str)] = &[
    ("That change could not be made, try again.", "Perubahan itu tidak dapat dibuat, coba lagi."),
    ("That change is too large to make while others are editing.", "Perubahan itu terlalu besar untuk dibuat saat orang lain sedang menyunting."),
    (
        "This change needs the connection to the other editors. Try again once you are reconnected.",
        "Perubahan ini memerlukan koneksi ke editor lain. Coba lagi setelah Anda tersambung kembali.",
    ),
    (
        "This feature is paused because someone in the file uses an older or different version of the editor. It works again when they reload.",
        "Fitur ini dijeda karena seseorang di berkas ini memakai versi editor yang lebih lama atau berbeda. Fitur ini berfungsi lagi setelah mereka memuat ulang.",
    ),
    ("Waiting for {name}'s change…", "Menunggu perubahan dari {name}…"),
    ("Making this change for everyone…", "Menerapkan perubahan ini untuk semua orang…"),
    ("{name} is changing {what}… Your typing continues in a moment.", "{name} sedang mengubah {what}… Ketikan Anda berlanjut sebentar lagi."),
    ("Still waiting for {name}'s change. Your typing is kept.", "Masih menunggu perubahan dari {name}. Ketikan Anda tetap tersimpan."),
    ("Updated. You can keep typing.", "Sudah diperbarui. Anda dapat terus mengetik."),
    ("You can keep typing.", "Anda dapat terus mengetik."),
    ("the slide design", "desain slide"),
    ("a table", "sebuah tabel"),
    ("a picture", "sebuah gambar"),
    ("comments and changes", "komentar dan perubahan"),
    ("the presentation", "presentasi"),
    ("Not available while editing live yet", "Belum tersedia saat menyunting langsung"),
    ("Pictures, video and audio can't be added while editing live yet", "Gambar, video, dan audio belum dapat ditambahkan saat menyunting langsung"),
    ("This file is read-only for you.", "Berkas ini hanya baca untuk Anda."),
    ("Editing is paused until the link to the other editors is back", "Penyuntingan dijeda sampai koneksi ke editor lain kembali"),
    ("Editing live", "Menyunting langsung"),
    ("Viewing", "Melihat"),
    ("Someone else changed this since; not undone", "Orang lain telah mengubah ini; tidak dibatalkan"),
    ("Your command will run once {name}'s change is done.", "Perintah Anda dijalankan setelah perubahan dari {name} selesai."),
];

#[cfg(test)]
mod tests {
    use super::ID;

    /// Every line a step shows has its Indonesian row, with the same placeholders.
    #[test]
    fn every_step_line_is_translated() {
        let keys =
            deckcraft_live::step::STEP_TEXTS.iter().chain([&deckcraft_live::NOT_YET_TEXT, &deckcraft_live::MEDIA_TEXT, &super::super::KEPT_TEXT]);
        for k in keys {
            let row = ID.iter().find(|(e, _)| e == k);
            assert!(row.is_some(), "{k} has an Indonesian row");
            if let Some((e, t)) = row {
                for ph in ["{name}", "{what}"] {
                    assert_eq!(e.contains(ph), t.contains(ph), "{k}: {ph} kept");
                }
            }
        }
    }
}
