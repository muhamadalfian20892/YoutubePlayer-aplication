# Ikut mengembangkan Tunevia

[Click here to read this guide in English](CONTRIBUTING.md)

Makasih sudah mau membantu! Semua orang boleh ikut, baik yang bisa ngoding maupun yang baru pertama kali membuka GitHub. Kalian boleh menulis dalam Bahasa Indonesia atau Inggris.

## Melaporkan bug

1. Lihat dulu [daftar issue](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/issues), siapa tahu sudah ada yang melaporkannya. Kalau sudah ada, tambahkan komentar di situ.
2. Kalau belum ada, [buka issue baru](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/issues/new/choose) lalu pilih **Bug report**.
3. Ceritakan apa yang kalian lakukan, apa yang terjadi, dan apa yang seharusnya terjadi. Link video dan menit kejadiannya sangat membantu.

**Jangan pernah mengirim cookies.txt, kata sandi, atau isi folder data Tunevia.** Dengan itu, orang lain bisa masuk ke akun Google kalian.

## Memberi ide

[Buka issue baru](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/issues/new/choose) lalu pilih **Idea**. Ceritakan apa yang mau kalian lakukan dan kenapa itu membantu. Tunevia memang dibuat supaya tetap kecil dan ringan, jadi mungkin ada ide yang aku tolak kalau NVDA atau Windows sudah bisa melakukannya dengan baik.

## Mengubah hal kecil, langsung dari browser

Kalian bisa memperbaiki salah ketik atau terjemahan tanpa memasang apa pun:

1. Masuk ke GitHub, lalu buka file yang mau diubah.
2. Pilih **Edit this file** (tombol pensil). GitHub membuatkan salinan milik kalian sendiri, namanya fork.
3. Buat perubahannya, lalu pilih **Commit changes** dan **Propose changes**.
4. Pilih **Create pull request**, lalu tulis satu kalimat tentang apa yang kalian ubah.

Pull request itu artinya cuma: "ini perubahanku, mau ditambahkan?" Aku akan membacanya, dan mungkin bertanya atau memberi saran dulu sebelum menerimanya.

## Memperbaiki terjemahan

Teks Bahasa Indonesia ada di `locales/id/LC_MESSAGES/messages.po`. Baris `msgid` berisi teks Inggrisnya, dan baris `msgstr` di bawahnya berisi terjemahannya. Ubah baris `msgstr` saja, dan biarkan semua `{}` tetap ada, karena Tunevia mengisinya dengan nama dan angka. File `messages.mo` tidak perlu disentuh. Aku yang membuatnya dari file kalian.

Mau menambah bahasa baru? Buka issue dulu ya, karena aplikasinya juga perlu sedikit diubah.

## Mengubah kode

1. Kalau perubahannya besar, buka issue dulu supaya bisa kita bicarakan. Jadi kerjaan kalian tidak sia-sia.
2. Fork repositorinya, lalu buat branch baru untuk perubahan kalian.
3. Pasang [Rust](https://rustup.rs) di Windows, lalu jalankan ini di folder proyek:

```powershell
cargo test
cargo build --release
```

4. Untuk mencoba aplikasinya, dibutuhkan juga file-file yang ada di rilis. Salin `Tunevia.exe` dari `target\release` ke folder hasil ekstrak **Windows.zip** dari [rilis terbaru](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/releases/latest).
5. Buka pull request. GitHub akan membuat dan mengetes perubahan kalian secara otomatis. Untuk yang pertama kali, aku harus menekan satu tombol dulu sebelum itu berjalan.

Tidak bisa memasang Rust? Buka saja pull request-nya, nanti GitHub yang membuatkan aplikasinya.

Sebelum membukanya, tolong pastikan:

- isinya hanya satu perubahan, supaya gampang diperiksa
- semuanya bisa dipakai hanya dengan keyboard, dan NVDA membaca setiap kontrol baru
- teks baru di aplikasi bisa diterjemahkan
- kalian sudah mencobanya langsung di aplikasi, bukan hanya lewat tes

[AGENTS.md](AGENTS.md) menjelaskan susunan kodenya dan aturan yang dipakai (dalam Bahasa Inggris). File itu ditulis untuk alat ngoding berbasis AI, tapi sama bergunanya buat manusia. Kalian boleh memakai AI, asalkan kalian memahami dan mengetes apa yang kalian kirim.

## Lisensi

Tunevia memakai [GNU General Public License versi 3 atau yang lebih baru](LICENSE). Dengan membuka pull request, kalian setuju kontribusi kalian dibagikan dengan lisensi yang sama, dan memastikan bahwa itu buatan kalian sendiri atau memang boleh kalian bagikan. Hak cipta atas karya kalian tetap milik kalian.

Kalau kalian menambahkan suara, library, atau kode dari tempat lain, beri tahu asalnya dan lisensinya. Tanpa itu, aku tidak bisa menerimanya.

## Saling menghargai

Bersabarlah dan hargai semua orang. Pengguna Tunevia datang dari segala umur dan tingkat pengalaman, dan banyak yang tunanetra atau low-vision. Hinaan, pelecehan, dan spam akan dihapus.
