//! Bahasa Indonesia for the live lines, until DeckCraft takes the craft-i18n catalogues whole.
//! The same rows are in craft-i18n `locales/id/deckcraft.tsv` (lane D1), which stays the source:
//! a translator changes them there, and this table follows.

/// (English key, Indonesian).
pub(super) const ID: &[(&str, &str)] = &[
    // Comment @mentions (MN1, `crate::mentions`).
    ("The mention could not be sent: {error}", "Sebutan tidak dapat dikirim: {error}"),
    ("{name} can't open this file", "{name} tidak dapat membuka berkas ini"),
    ("Share and mention", "Bagikan dan sebut"),
    ("Cancel", "Batal"),
    ("Shared with {name} and told them about your comment.", "Dibagikan kepada {name} dan mereka sudah diberi tahu tentang komentar Anda."),
    ("Couldn't share with {name}: {error}", "Tidak dapat berbagi dengan {name}: {error}"),
    ("can't open this file yet", "belum dapat membuka berkas ini"),
    ("People to mention", "Orang yang dapat disebut"),
    ("{name} was not told: {error}", "{name} tidak diberi tahu: {error}"),
    ("mentions are turned off on this server", "sebutan dimatikan di server ini"),
    ("the server did not accept the request", "server tidak menerima permintaan ini"),
    ("you are not allowed to do that", "Anda tidak diizinkan melakukannya"),
    ("the file was not found", "berkas tidak ditemukan"),
    ("the server is busy, try again in a moment", "server sedang sibuk, coba lagi sebentar lagi"),
    ("the server could not be reached", "server tidak dapat dihubungi"),
    ("you are not allowed to share this file", "Anda tidak diizinkan membagikan berkas ini"),
    ("sharing by email is turned off on this server", "berbagi lewat email dimatikan di server ini"),
    ("the file could not be shared", "berkas tidak dapat dibagikan"),
    ("the notification could not be delivered", "notifikasi tidak dapat dikirim"),
    ("the email could not be sent", "email tidak dapat dikirim"),
    (
        "this server needs a password on email shares, so share it from the Share panel",
        "server ini mewajibkan kata sandi untuk berbagi lewat email, jadi bagikan dari panel Bagikan",
    ),
    (
        "they were already told about this file many times today, try again tomorrow",
        "mereka sudah berkali-kali diberi tahu tentang berkas ini hari ini, coba lagi besok",
    ),
    ("your session ended, reload the page to sign in again", "sesi Anda berakhir, muat ulang halaman untuk masuk lagi"),
    ("you're signed out, sign in through udinCraft Launcher", "Anda sudah keluar, masuk lagi melalui udinCraft Launcher"),
    ("{name} was told in Nextcloud, but the email could not be sent.", "{name} sudah diberi tahu di Nextcloud, tetapi email tidak dapat dikirim."),
    (
        "Shared with {name} and told them in Nextcloud, but the email could not be sent.",
        "Dibagikan kepada {name} dan mereka sudah diberi tahu di Nextcloud, tetapi email tidak dapat dikirim.",
    ),
    ("Shared with {name}, but they were not told: {error}", "Dibagikan kepada {name}, tetapi mereka tidak diberi tahu: {error}"),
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
    ("{name} is changing {what}… You can edit again in a moment.", "{name} sedang mengubah {what}… Anda dapat menyunting lagi sebentar lagi."),
    ("Still waiting for {name}'s change. Your commands are kept.", "Masih menunggu perubahan dari {name}. Perintah Anda tetap tersimpan."),
    ("Updated. You can keep editing.", "Sudah diperbarui. Anda dapat terus menyunting."),
    ("You can keep editing.", "Anda dapat terus menyunting."),
    ("Wait a moment: another editor's change is being made.", "Tunggu sebentar: perubahan dari editor lain sedang dibuat."),
    ("What this change was for is gone, so it was not made.", "Yang dituju perubahan ini sudah tidak ada, jadi perubahan tidak dibuat."),
    (
        "This Undo would change {what}, which someone else has changed since. It wasn't undone.",
        "Urungkan ini akan mengubah {what}, yang sudah diubah orang lain sejak itu. Tindakan tidak diurungkan.",
    ),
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
    (
        "Revert isn't available while editing live: the file is the room's. Leave the live session to go back to the saved file.",
        "Kembalikan tidak tersedia saat menyunting langsung: berkas ini milik sesi bersama. Tinggalkan sesi langsung untuk kembali ke berkas yang tersimpan.",
    ),
    (
        "Accepting compared changes isn't available while editing live. Leave the live session to accept them.",
        "Menerima perubahan hasil perbandingan tidak tersedia saat menyunting langsung. Tinggalkan sesi langsung untuk menerimanya.",
    ),
    ("Your command will run once {name}'s change is done.", "Perintah Anda dijalankan setelah perubahan dari {name} selesai."),
];

#[cfg(test)]
mod tests {
    use super::ID;

    /// Every line a step shows has its Indonesian row, with the same placeholders.
    #[test]
    fn every_step_line_is_translated() {
        let keys = deckcraft_live::step::STEP_TEXTS
            .iter()
            .chain([&deckcraft_live::NOT_YET_TEXT, &deckcraft_live::MEDIA_TEXT, &super::super::KEPT_TEXT])
            .chain(crate::mentions::MENTION_TEXTS);
        for k in keys {
            let row = ID.iter().find(|(e, _)| e == k);
            assert!(row.is_some(), "{k} has an Indonesian row");
            if let Some((e, t)) = row {
                for ph in ["{name}", "{what}", "{error}"] {
                    assert_eq!(e.contains(ph), t.contains(ph), "{k}: {ph} kept");
                }
            }
        }
    }
}
