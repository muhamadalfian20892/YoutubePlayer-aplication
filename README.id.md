# Tunevia

[Click here to read this README in English](README.md)

Aku bikin Tunevia sebagai pemutar Windows buat siapa saja yang suka dengerin YouTube sambil tetap pakai keyboard. Kalian bisa mencari sesuatu, tekan Enter untuk memutarnya, lalu terus mendengarkan sambil mengerjakan hal lain di Windows. Semua tombol, daftar, tab, dan menunya bawaan Windows, jadi bisa dibaca NVDA. Tunevia juga bisa mengirim suara dan braille langsung ke NVDA, dan kalian bisa memilih seberapa banyak yang diumumkan.

## Mulai memakai Tunevia

Cara paling gampang: unduh file **Setup.exe** dari rilis terbaru lalu jalankan. Kalau kalian lebih suka menyimpan Tunevia di folder sendiri, unduh **Windows.zip**, ekstrak semua isinya, lalu buka `Tunevia.exe` di dalamnya. Jangan pisahkan `Tunevia.exe` dari folder-folder di sebelahnya, karena di situ ada mesin audio, terjemahan, dan file lain yang dibutuhkan. [Unduh rilis terbaru](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/releases/latest)

Pengaturan, riwayat, favorit, dan playlist kalian disimpan di `%APPDATA%\tunevia`. Kalau kalian mau semua itu ikut dibawa bersama aplikasinya, misalnya di flashdisk, buat file kosong bernama `portable.dat` atau `portable.txt` di sebelah `Tunevia.exe` sebelum membukanya. Tunevia akan memakai folder `data/` di situ.

Sudah memakai Tunevia? Buka **Bantuan → Periksa Pembaruan**, lalu pilih untuk memperbarui sekarang. Kalau ada pembaruan kecil yang cocok dengan versi kalian, Tunevia hanya mengunduh itu. [Lihat semua rilis](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/releases)

## Mencari sesuatu untuk diputar

Ada pencarian YouTube dan YouTube Music, tangga lagu yang bisa dipilih per negara, dan Radar yang memberi rekomendasi dari apa yang kalian dengarkan. Kalian juga bisa membuka link video atau playlist, menjelajahi channel lewat `@handle`-nya, atau memulai radio dari menu konteks sebuah lagu, supaya Tunevia lanjut ke video yang mirip setelah lagunya selesai.

Kalian bisa masuk dengan akun Google di tab YouTube Saya. Di situ ada rekomendasi, langganan, playlist, Tonton Nanti, dan riwayat tontonan kalian. Kalian juga bisa menyukai video dan berlangganan channel tanpa keluar dari Tunevia. Masuknya lewat browser yang sudah kalian punya, jadi Tunevia tetap kecil.

Di tab yang sama ada Shorts yang tidak ada habisnya, baik sudah masuk maupun belum. Pindah video dengan Panah Atas dan Bawah, atau nyalakan gulir otomatis lalu tinggal dengarkan.

Favorit dan playlist lokal menyimpan hal yang mau kalian putar lagi, dan antrean cocok kalau kalian sudah tahu mau dengar apa setelah ini. Riwayat bisa dicari dan diekspor sebagai M3U atau PLS. Ada juga lirik, komentar, bab, penanda, pengatur waktu tidur, dan jendela terpisah untuk menonton videonya.

## Mendengarkan dan berpindah

Ada Equalizer 10 band dengan preset buatan sendiri, Audio Spasial, serta pengaturan bass, kejernihan vokal, dan kenyaringan. Kalian bisa mengubah kecepatan, memilih perangkat suara, memilih bahasa audio kalau videonya punya lebih dari satu, atau menyalakan mode Lossless.

- **Ctrl+1** sampai **Ctrl+9** dan **Ctrl+0** untuk pindah tab. **Ctrl+J** membuka Shorts di YouTube Saya.
- **Enter** memutar yang dipilih. **Shift+F10** atau tombol **Aplikasi** membuka menu konteks.
- **Ctrl+K** membuka Palet Perintah. Di Pemutar Audio, **Spasi** untuk putar atau jeda dan **T** membacakan waktu.
- **Ctrl+E** membuka Equalizer, **Ctrl+Shift+Q** membuka antrean, dan **Ctrl+D** membuka Pengunduh.

Tunevia tersedia dalam Bahasa Indonesia dan Inggris. Pintasan dan pengaturan lainnya ada di [panduan lengkap](docs/readme_id.txt), dan perubahan tiap versi ada di [changelog](docs/changelog_id.txt).

## Privasi

Tunevia tidak punya server sendiri, tidak ada iklan, dan tidak melacak kalian. Pengaturan, riwayat, dan playlist kalian tetap di komputer kalian. Kalau kalian masuk dengan akun Google, Tunevia tidak pernah melihat kata sandinya, dan data masuknya juga disimpan terenkripsi di komputer kalian.

Tunevia hanya terhubung ke yang dibutuhkan: YouTube dan Google untuk mencari dan memutar video, GitHub untuk pembaruan dan alat unduhan, SponsorBlock untuk mencari bagian sponsor, dan LRCLIB untuk lirik. SponsorBlock menerima ID video yang kalian putar, dan ini bisa dimatikan di Pengaturan.

## Disclaimer

- Tunevia adalah proyek independen. Aplikasi ini tidak dibuat, disponsori, atau didukung oleh YouTube maupun Google. YouTube dan YouTube Music adalah merek dagang Google LLC.
- Video dan musiknya milik orang yang membuatnya. Tunevia tidak menyimpannya di server dan tidak menjualnya.
- Tolong hanya unduh yang memang boleh kalian simpan, misalnya video kalian sendiri atau yang pemiliknya memberi izin. Kalian bertanggung jawab untuk mengikuti [Persyaratan Layanan YouTube](https://www.youtube.com/t/terms) dan hukum di tempat kalian.
- Tunevia diberikan tanpa jaminan apa pun. YouTube bisa berubah kapan saja, jadi mungkin ada yang berhenti berfungsi sampai aku memperbarui aplikasinya.

Kalau kalian pemilik hak atas sesuatu di repositori ini dan merasa itu tidak seharusnya ada di sini, silakan [buka issue](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/issues/new/choose) dan aku akan memeriksanya.

## Ikut membantu

Kalian tidak harus bisa ngoding untuk membantu. Melaporkan bug, memberi ide, atau memperbaiki terjemahan semuanya berarti. [Panduan kontribusi](CONTRIBUTING.id.md) menjelaskannya langkah demi langkah, termasuk cara membuka pull request pertama kalian.

Kalau ada yang rusak, [ceritakan di sini](https://github.com/muhamadalfian20892/YoutubePlayer-aplication/issues/new/choose). Formulirnya sudah menanyakan semua yang aku butuhkan. Kalau kalian menemukan masalah keamanan, baca dulu [halaman keamanan](SECURITY.md).

Cara membuat Tunevia sendiri dari kode sumbernya juga ada di panduan kontribusi. Versi Python yang lama disimpan di [legacy/](legacy/).

## Terima kasih banyak

Tunevia berdiri di atas karya banyak orang yang mau berbagi:

- **VideoLAN** untuk VLC, yang memutar suara dan videonya
- **FFmpeg** dan **Gyan Doshi**, yang membuat versi Windows-nya, untuk mengubah format unduhan
- **yt-dlp** dan semua yang merawatnya, untuk unduhan dan membuka video yang sulit
- **NV Access** dan komunitas **NVDA**, untuk pembaca layar yang jadi awal dari semua ini
- **SponsorBlock** dan semua orang yang menandai bagian sponsor di sana
- **LRCLIB** untuk liriknya
- **Pixabay** dan para kreatornya, untuk sebagian besar efek suaranya

Dan makasih buat semua yang sudah mencoba Tunevia, mengirim laporan bug, dan mengenalkannya ke teman-teman.

## Lisensi

Hak cipta (C) 2025-2027 Muhamad Alfian dan para kontributor Tunevia.

Tunevia gratis dan open source dengan lisensi [GNU General Public License versi 3 atau yang lebih baru](LICENSE). Singkatnya:

- Kalian boleh memakai Tunevia gratis, untuk apa saja.
- Kalian boleh membagikannya, melihat cara kerjanya, dan mengubahnya.
- Kalau kalian membagikan versi buatan sendiri, versi itu juga harus open source dengan lisensi yang sama, dan kode sumbernya harus tersedia.

Ringkasan ini hanya untuk membantu. Yang berlaku tetap isi lisensinya. Tunevia 2.0.4 dan sebelumnya dirilis dengan Lisensi MIT, dan versi-versi itu tetap memakainya. Efek suara dan proyek lain yang ikut dibagikan bersama Tunevia punya lisensinya masing-masing, dan daftarnya ada di [licenses/README.txt](licenses/README.txt).
