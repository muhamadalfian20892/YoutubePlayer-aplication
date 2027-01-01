T U N E V I A
=============

Versi: 2.1.0
Penulis: Muhamad Alfian


HALO DAN SELAMAT DATANG
-----------------------
Hai semuanya. Aku Muhamad Alfian, orang yang ngabisin terlalu banyak waktu luang buat ngoding proyek ini. Makasih banget udah download Tunevia. Aku pengen luangin waktu buat bener-bener ngejelasin program ini tuh apa, kenapa aku bikin, dan gimana cara kerja semua fitur di dalemnya.

Aku ini tunanetra, dan tiap hari aku bergantung banget sama pembaca layar (screen reader) NVDA buat pake komputer. Awalnya aku bikin Tunevia karena sebel banget pake web browser biasa cuma buat dengerin YouTube. Browser makan RAM gede banget, tab-nya gampang ilang kalau buka banyak halaman sekaligus, dan tampilan web itu bikin pusing pengguna pembaca layar kalau kita cuma pengen dengerin musik di latar belakang sambil kerja.

Jadi aku mutusin buat bikin program desktop sendiri. Tujuannya simpel: nyambung langsung ke YouTube dan YouTube Music, loading cepet, muter audio tanpa muat video berat kecuali kalau memang diminta, dan 100 persen nyaman dipakai cuma modal keyboard.

File readme ini memang sengaja panjang karena aku pengen kalian tau persis fungsi tiap bagian dan gimana semuanya bekerja di balik layar.


SEBELUM MULAI: PERSIAPAN (SETUP)
--------------------------------
Tunevia 2.0.0 adalah aplikasi desktop Windows native yang berdiri sendiri, jadi kalian nggak perlu lagi instal Python atau runtime tambahan apa pun. Pemakaian RAM-nya biasanya cuma sekitar 20 sampai 38 MB aja waktu lagi muter lagu.

Pertama, Tunevia memakai mesin VLC Media Player buat decode audio dan video. Kalian nggak perlu instal VLC di komputer karena file VLC yang dibutuhkan udah ada di dalem folder 'libs' tepat di sebelah Tunevia.exe.

Kedua, pemutaran audio YouTube biasa sekarang jalan lewat mesin streaming langsung bawaan Tunevia dengan chunked buffering lokal. Artinya kalian nggak perlu nunggu proses yt-dlp atau Node muter-muter dulu tiap kali mau puter lagu, jadi lagu biasanya udah mulai bunyi dalam waktu kurang dari satu detik.

Ketiga, Tunevia tetap memakai yt-dlp (bersama ffmpeg.exe di folder 'libs') buat jendela Downloader dan sebagai cadangan otomatis kalau ada video tertentu yang butuh penanganan ekstra. Kalian nggak usah instal yt-dlp sendiri; Tunevia bakal otomatis mengunduh yt-dlp.exe saat dibutuhkan.

Terakhir, kalau kalian pengen Tunevia jadi sepenuhnya portabel (misalnya disimpan di flashdisk atau satu folder khusus), bikin aja file kosong bernama 'portable.dat' atau 'portable.txt' di sebelah Tunevia.exe. Nanti semua pengaturan, riwayat, favorit, dan playlist disimpan di folder lokal 'data', bukan di '%APPDATA%\tunevia'.


TAMPILAN UTAMA
--------------
Waktu buka Tunevia, kalian bakal ketemu tampilan Windows klasik yang rapi dengan 10 tab di bagian atas. Kalian bisa klik tab pakai mouse, atau tahan Control lalu tekan angka 1 sampai 9 (`Ctrl + 1` sampai `Ctrl + 9`) buat lompat langsung antar tab. Control dan 0 (`Ctrl + 0`) membuka tab kesepuluh, dan `Ctrl + J` membuka Shorts di tab yang sama.

Pas pertama kali jalanin Tunevia, ada dialog Onboarding supaya kalian bisa milih preset awal (seperti Recommended Settings, Music Player, Music + Discovery, atau Power User) sekaligus milih apakah efek suara UI mau dinyalain atau dimatiin. Semua pilihan ini tetap bisa diubah kapan aja di tab Pengaturan.

Yuk kita bahas satu per satu semua 10 tab yang ada.


TAB 1: PENCARIAN YOUTUBE (Ctrl + 1)
-----------------------------------
Ini titik awal kalian. Di bagian atas ada kolom pencarian. Kalian bisa ketik judul lagu, podcast, atau nama artis, tempel link YouTube langsung, tempel link satu YouTube Playlist penuh buat muat seluruh isinya, atau ketik `@handle` channel buat jelajah video dari channel tersebut (lengkap dengan tombol Load More buat muat video lebih lama).

Tunevia juga menyimpan Search History supaya pencarian lama gampang dibuka lagi, dan kalian bisa nyalain Live Search Suggestions di Pengaturan kalau mau saran otomatis sambil ngetik.

Pas tekan Enter, daftar di bawah terisi hasil pencarian yang menampilkan judul lengkap, durasi, dan nama channel. Tekan Enter di item mana aja buat langsung memutar lagunya.

Tekan tombol Applications, `Shift + F10`, atau klik kanan di item mana aja buat buka menu konteks native:
- Play Audio: Langsung memuat audio dan memutar lagu.
- Add to Queue: Memasukkan lagu ke antrean Up-Next Queue.
- Download with Downloader: Mengirim video ke jendela Downloader.
- Add to Favorites: Menyimpan lagu ke tab Favorit.
- Add to Local Playlist: Memasukkan lagu langsung ke salah satu playlist lokal kalian di dalam Favorit.
- View videos by this uploader: Membuka daftar unggahan dari channel tersebut.
- Start Radio: Memutar lagu lalu otomatis nyari lagu-lagu mirip buat diputar terus-terusan.
- Copy Link: Menyalin URL YouTube ke clipboard.

Hasil pencarian juga di-cache selama sesi berjalan, jadi kalau nyari kata yang sama lagi, hasilnya muncul seketika.


TAB 2: DISCOVERY (Ctrl + 2)
---------------------------
Kalau lagi bingung mau nyari apa, buka tab Discovery. Tunevia memuat dua daftar berdampingan: "Trending Songs (Global)" dan "New Releases", lengkap dengan tombol Refresh di atas.

Tekan Enter buat muter lagunya, atau buka menu konteks pakai Applications, `Shift + F10`, atau klik kanan buat masukin ke antrean, favorit, playlist lokal, atau downloader.


TAB 3: RADAR (Ctrl + 3)
-----------------------
Radar bantu kalian nemuin musik baru murni dari riwayat dengerin kalian sendiri di Tunevia, tanpa perlu login atau pelacakan akun.

Klik tombol "Scan", lalu Tunevia bakal memeriksa beberapa artis dan lagu dari riwayat putar terbaru kalian, mencari lagu terkait dari YouTube, dan otomatis menyaring lagu yang sudah pernah kalian putar.


TAB 4: AUDIO PLAYER (Ctrl + 4)
------------------------------
Ini pusat kontrol pemutaran kalian. Di bagian atas ada kotak status yang nampilin judul lagu yang sedang diputar, nama channel, dan info pemutaran.

Di bawahnya ada Seek Bar dan slider Volume, disusul tombol Play/Pause, Stop, Previous Track, dan Next Track.

Waktu berada di tab Audio Player, pintasan satu tombol bikin kontrol keyboard kerasa ngebut:
- Spasi: Play atau Pause.
- Panah Kiri / Kanan: Mundur atau maju sesuai interval seek. Seek ini didukung sliding cache 2 MB, jadi lompat ke depan atau belakang kerasa langsung nyaut.
- Panah Atas / Bawah: Naikin atau turunin volume.
- Angka 0 sampai 9: Lompat langsung ke posisi 0% sampai 90% dari durasi lagu.
- T: Membacakan waktu saat ini dan total durasi lewat NVDA.
- I: Membacakan info stream lengkap seperti codec, bitrate, sample rate, dan efek audio yang aktif.

Di bawah tombol utama ada alat-alat audio dan pemutaran:
- Playback Speed: Atur kecepatan putar mulai dari 0.25x sampai 2.0x.
- Audio Output Device: Pilih perangkat speaker atau headphone Windows mana yang mau dipakai Tunevia buat mengeluarkan suara.
- Equalizer (Ctrl + E): Membuka Equalizer 10-band bawaan yang berjalan real-time di 48 kHz. Kalian bisa pilih preset bawaan, simpan atau hapus preset sendiri, dan atur slider Pre-amp (0 sampai 200 persen, dipetakan ke -12 dB sampai +12 dB dengan 100 persen di 0 dB). Perubahan langsung terasa sekitar 40 sampai 60 ms tepat sebelum suara keluar tanpa perlu memutus lagu atau bikin waktu durasi lompat-lompat.
- Audio Track: Kalau video YouTube punya beberapa trek bahasa (mendukung 13 bahasa atau lebih), kalian bisa ganti bahasa secara langsung di sini. Ctrl + Shift + T membuka daftar yang sama dari mana saja, juga buat Shorts dan di jendela Video Player. Daftarnya menyebutkan mana yang asli dan mana yang dub. Tunevia selalu mulai dengan audio asli, kecuali kalian memilih Bahasa Audio Pilihan di Pengaturan.
- Mode Lossless (Ctrl + Shift + L): Mengaktifkan audio YouTube bitrate tinggi dan jalur Lossless Bit-Perfect bypass yang bersih kalau kalian mau suara mentah tanpa diproses efek.
- Shuffle (Ctrl + S) dan Repeat (Ctrl + R): Acak urutan putar atau ganti mode ulang (Off, Repeat One, Repeat All).
- Mono Audio (Ctrl + M): Menggabungkan stereo jadi satu saluran mono.
- Spatial Audio (Ctrl + Shift + S buat toggle, Ctrl + Shift + E buat pengaturan): Memperlebar panggung suara dan memberi ruang secara real-time di 48 kHz pakai lima preset (Subtle Air, Studio Wide, Concert Hall, 3D Headphones, Ultra Wide) atau geser sendiri slider Width (100-250%), Room Size (0-100%), dan 3D Depth (0-100%).
- Efek DSP Tambahan: Atur Bass Boost (Ctrl + Shift + B) dan nyalain Vocal Clarity (Ctrl + Shift + V).
- Utilitas Pemutaran: Atur A-B Loop (Ctrl + Shift + A), Sleep Timer dengan fade-out (Ctrl + Shift + Z), kelola antrean di Up-Next Queue Manager (Ctrl + Shift + Q), navigasi Chapter (Ctrl + H, Ctrl + [ / Ctrl + ]), atau buka Bookmarks Manager (Ctrl + B) buat nyimpen dan lompat balik ke momen penting dengan catatan.
- Show Video: Bawaannya Tunevia cuma muter audio buat hemat kuota dan RAM. Klik Show Video kalau kalian pengen nonton videonya di jendela Video Player terpisah, lalu tutup jendelanya buat balik bersih ke mode audio saja.


TAB 5: HISTORY (Ctrl + 5)
-------------------------
Setiap lagu yang kalian putar tercatat di History. Di bagian atas ada kotak cari dan filter supaya kalian tinggal ketik sebagian judul atau nama channel dan daftarnya langsung menyempit. Tekan Enter buat muter ulang, tekan `Ctrl + C` atau pakai menu konteks buat salin link, atau ekspor riwayat jadi file playlist `.m3u` atau `.pls`.


TAB 6: FAVORIT (Ctrl + 6)
-------------------------
Tab Favorit sekarang memuat lagu favorit kalian sekaligus pengelolaan Local Playlists.

Di dalam tab ini, kalian bisa bikin playlist lokal baru, mengganti namanya, menghapus playlist, mengatur ulang urutan lagu di dalamnya, menghapus item tertentu, atau memutar seluruh isi playlist sekaligus. Kalian juga bisa menambahkan lagu ke playlist lokal mana aja langsung dari menu konteks di tab Pencarian, Discovery, Radar, atau History.


TAB 7: LIRIK (Ctrl + 7) - TOLONG BACA BAGIAN INI
------------------------------------------------
Tab Lirik berisi kotak teks read-only yang lebar buat baca lirik nyaman dengan NVDA (dan tombol Tab bisa langsung keluar dari kotak teks ini dengan rapi kapan saja). Di bagian bawah ada kotak pencarian manual yang memakai LRCLIB. Kalian bisa mencari lirik cukup dengan judul lagu saja tanpa wajib mengisi nama artis, walaupun mengisi artis tetap membantu kalau judul lagunya umum. Kalian juga bisa menyimpan lirik ke file teks.

Di Pengaturan, ada opsi "Auto-fetch lyrics". Kalau dinyalakan, Tunevia otomatis nyari lirik tiap kali lagu mulai diputar.

Cuma perlu diingat, sistem otomatis ini belum tentu selalu tahu apakah video YouTube yang lagi diputar itu beneran lagu atau cuma orang ngobrol. Kalau kalian sering dengerin podcast, tutorial, atau video esai, Tunevia bakal tetap mencoba mencari judul video itu. Saran jujur dariku: kalau kalian lebih sering dengerin video non-musik, biarkan Auto-fetch MATI dan pakai kotak pencarian manual pas lagi pengen baca lirik lagu.


TAB 8: PENGATURAN (Ctrl + 8)
----------------------------
Pengaturan dikelompokkan rapi di sidebar sebelah kiri supaya gampang dicari:
- Feature Manager dan Preset Onboarding: Nyalain atau matiin fitur serta tab opsional kapan aja, atau terapkan ulang preset.
- Tab Management: Atur tab mana saja yang tampil dan ubah urutannya sesuai selera.
- Per-Event Sound Settings: Atur volume efek suara utama serta nyalain, matiin, atau atur volume masing-masing dari ke-12 suara antarmuka.
- Aksesibilitas dan Umum: Ganti bahasa Inggris atau Indonesia, atur tingkat pengumuman NVDA (Off, Quiet, Default, Verbose), pilih tema Terang atau Gelap, nyalain Always on Top, Minimize to System Tray, atau pantau link Clipboard.
- Pencarian, Pemutaran, dan Downloader: Pilih mode pencarian (YouTube atau YouTube Music), nyalain Live Search Suggestions, atur interval seek, aktifkan SponsorBlock otomatis, Audio Normalization, bahasa trek audio pilihan, muat file `cookies.txt` buat video yang dibatasi usia, serta atur batas ambil komentar (Comment Fetch Limit).


TAB 9: BANTUAN (Ctrl + 9)
-------------------------
Penampil panduan pengguna dan daftar pintasan keyboard langsung di dalam aplikasi, dilengkapi menu buat buka Readme lengkap, baca Changelog, cek pembaruan lewat installer Update bawaan, serta info Tentang Aplikasi.


TAB 10: YOUTUBE SAYA (Ctrl + 0)
-------------------------------
Masuk pakai akun Google supaya kalian bisa pakai YouTube seperti biasanya. Tekan Masuk dengan Google, lalu browser yang biasa kalian pakai terbuka. Pilih akun, izinkan aksesnya, lalu kembali ke Tunevia. Google mungkin menyebutnya YouTube di TV, karena ini cara masuk yang dipakai YouTube di TV. Kalau Google meminta kode, kodenya ada di tab YouTube Saya. Kalau halamannya tidak sengaja tertutup, tekan Masuk dengan Google lagi. Tunevia tidak pernah melihat password kalian, dan data login disimpan terenkripsi khusus untuk akun Windows kalian. Kalian juga bisa tekan Impor cookies.txt dan memilih file yang diekspor dari browser.

- Tampilkan: Pilih Beranda, Shorts, Subscription, Tonton Nanti, Video yang Disukai, Histori Tontonan, Playlist Kamu, atau Channel yang Di-subscribe.
- Enter memutar video, atau membuka playlist dan channel. Backspace atau tombol Kembali membawa kalian ke daftar sebelumnya.
- Putar Semua memutar video pertama dan memasukkan sisanya ke antrean. Muat Lebih Banyak menambahkan halaman berikutnya, tapi halaman itu juga dimuat sendiri sebelum kalian sampai di ujung daftar.
- Menu konteks playlist dan channel berisi Buka, Putar Semua, Salin Tautan, dan Buka di Browser.
- Delete menghapus video yang dipilih dari Tonton Nanti, Video yang Disukai, atau playlist yang sedang dibuka.
- Menu konteks di semua daftar lagu punya submenu YouTube Saya buat suka, Tonton Nanti, playlist YouTube, dan subscribe.
- Ctrl + L menyukai video yang sedang diputar, dan Ctrl + Shift + W menyimpannya ke Tonton Nanti.
- Yang kalian putar masuk ke histori tontonan YouTube. Hapus centang di bagian bawah tab kalau kalian tidak mau.

Google bisa mengakhiri sesi login kapan saja. Kalau itu terjadi, Tunevia akan meminta kalian masuk lagi.


SHORTS DI YOUTUBE SAYA (Ctrl + J)
---------------------------------
Shorts YouTube yang tidak ada habisnya. Pilih Shorts di kotak Tampilkan di tab YouTube Saya, atau tekan Ctrl + J dari mana saja di Tunevia. Kalian tidak harus masuk akun buat ini. Kalau kalian sudah masuk, Tunevia meminta Shorts untuk akun kalian ke YouTube. Ctrl + J menaruh fokus di panel gulir, dan Short pertama mulai sendiri kecuali ada yang lain sedang diputar.

- Bawah pindah ke Short berikutnya, dan Atas kembali ke yang sebelumnya.
- Spasi atau Enter buat jeda dan lanjut. Kalau ada yang lain sedang diputar, tombol ini memulai Short yang dipilih.
- Kiri dan Kanan buat mundur dan maju. T membacakan waktu, dan 0 sampai 9 lompat ke posisi tertentu.
- Tab buat keluar dari panel. Short-nya tetap diputar.
- Gulir otomatis: Biasanya satu Short diulang terus sampai kalian menggulir. Centang kotak ini, dan Tunevia pindah sendiri ke yang berikutnya setiap kali satu Short selesai. Pilihan kalian tetap tersimpan.
- Alt + Shift + N dan Alt + Shift + B juga pindah ke Short berikutnya dan sebelumnya, bahkan saat kalian di program lain.
- Ctrl + Shift + T mengganti trek audio kalau Short-nya punya dub. Tunevia mulai dengan audio asli.
- Menu konteksnya sama seperti di daftar lagu lain. Shorts tidak masuk ke Riwayat.


JENDELA DOWNLOADER (Ctrl + D)
-----------------------------
Buka Downloader lewat `Ctrl + D`, tombol Downloader di tab Pencarian YouTube, menu konteks lagu ("Download with Downloader"), menu bar, atau Command Palette.

Downloader mendukung antrean dan unduhan massal (batch). Tambah URL satu per satu atau klik Add Links buat paste banyak link sekaligus maupun impor dari file `.txt`. Pilih Audio Only (MP3, M4A, Opus, WAV, atau FLAC) atau Video sesuai resolusi yang diinginkan, pilih folder tujuan, klik Open Folder buat langsung buka folder hasil unduhan, jeda atau lanjutkan antrean, atau klik Cancel Download kapan aja kalau mau batalin unduhan yang sedang jalan.


COMMAND PALETTE (Ctrl + K)
--------------------------
Tekan `Ctrl + K` di mana aja di dalam Tunevia buat membuka daftar aksi yang bisa dicari. Ketik "dark" buat ganti tema, "shuffle" buat acak lagu, "sound" buat Sound Settings, "queue" buat Up-Next Queue, "down" buat Downloader, atau "update" buat cek pembaruan, lalu tekan Enter.


GLOBAL HOTKEYS (PINTASAN GLOBAL)
--------------------------------
Kontrol Tunevia dari mana aja di Windows saat aplikasi jalan di latar belakang:
- Alt + Shift + P: Play atau Pause.
- Alt + Shift + N: Lagu berikutnya (Next).
- Alt + Shift + B: Lagu sebelumnya (Previous).
- Alt + Shift + W: Menampilkan atau menyembunyikan jendela Tunevia.
- Alt + Shift + Panah Atas / Bawah: Naikin atau turunin volume.
- Alt + Shift + Panah Kiri / Kanan: Mundur atau maju di lagu yang sedang diputar.

Pintasan ini juga bisa diubah sendiri di Pengaturan.


SYSTEM TRAY
-----------
Kalau Minimize to System Tray aktif, Tunevia duduk rapi di area notifikasi Windows. Klik kanan ikon tray buat buka menu cepat: buka lagi jendela, Play/Pause, lompat ke Next atau Previous, atau keluar dari Tunevia.


PENAMPIL KOMENTAR VIDEO
-----------------------
Waktu video lagi diputar, kalian bisa buka jendela Komentar Video buat baca komentar dalam bentuk daftar teks bersih tanpa grafis website yang berat. Tekan Enter di komentar mana aja buat baca atau salin teks lengkapnya.


CATATAN SOAL BUG DAN VIDEO BATASAN USIA
---------------------------------------
Aku bikin Tunevia di waktu luang, jadi kalau ada video YouTube yang gagal diputar atau ke-skip, sebagian besar penyebabnya karena video itu dibatasi usia (Age-Restricted) atau butuh login. Masuk lewat tab YouTube Saya, lalu Tunevia membuka video itu dengan akun kalian. Ini sedikit lebih lama dari biasanya, terutama yang pertama kali. Tidak ada yang perlu dipasang, karena Tunevia memakai Edge, Chrome, atau Brave yang sudah ada di komputer kalian di latar belakang. Akun kalian juga harus diizinkan menonton videonya, jadi YouTube mungkin meminta kalian mengonfirmasi usia di situsnya dulu. Kalian juga bisa mengekspor file `cookies.txt` dari browser lalu memilihnya di tab Pengaturan.


LISENSI, PRIVASI, DAN DISCLAIMER
--------------------------------
Tunevia gratis dan open source dengan lisensi GNU General Public License versi 3 atau yang lebih baru. Kalian boleh memakai, membagikan, dan mengubahnya. Kalau kalian membagikan versi yang sudah diubah, kode sumbernya juga harus tetap terbuka. Isi lengkap lisensinya ada di LICENSE.txt di sebelah Tunevia.exe, dan folder 'licenses' berisi daftar proyek lain yang ikut dibagikan bersama Tunevia.

Tunevia adalah proyek independen. Aplikasi ini tidak dibuat, disponsori, atau didukung oleh YouTube maupun Google. YouTube dan YouTube Music adalah merek dagang Google LLC.

Video dan musiknya milik orang yang membuatnya. Tunevia tidak menyimpan satu pun di server sendiri. Tolong hanya unduh yang memang boleh kalian simpan, misalnya video kalian sendiri atau yang pemiliknya memberi izin, dan ikuti Persyaratan Layanan YouTube serta hukum di tempat kalian. Tunevia diberikan tanpa jaminan apa pun, jadi risiko pemakaiannya kalian tanggung sendiri.

Tunevia tidak punya server sendiri, tidak ada iklan, dan tidak melacak kalian. Pengaturan, riwayat, dan login kalian tetap di komputer kalian. Tunevia terhubung ke YouTube dan Google untuk memutar video, ke GitHub untuk pembaruan dan alat unduhan, ke SponsorBlock untuk mencari bagian sponsor, dan ke LRCLIB saat kalian mencari lirik. SponsorBlock dan pengecekan pembaruan otomatis bisa dimatikan di Pengaturan.


TERIMA KASIH
------------
Tunevia tidak akan ada tanpa VLC dari VideoLAN, FFmpeg, yt-dlp, NVDA dari NV Access, SponsorBlock dan semua orang yang menandai bagian videonya, serta LRCLIB. Makasih banyak buat mereka semua, dan buat semua yang sudah mencoba Tunevia dan mengirim laporan bug.


KONTAK DAN OPEN SOURCE
----------------------
Tunevia sepenuhnya open source. Aku bikin aplikasi ini supaya dengerin YouTube jadi cepat, ringan, dan benar-benar nyaman buat semua orang, terutama temen-temen tunanetra dan low-vision yang mengandalkan NVDA serta keyboard. Kalau kalian bisa ngoding dan pengen ngulik cara kerja mesin audio, streaming YouTube, atau integrasi NVDA-nya, semua kodenya terbuka buat dilihat, diubah, dan dikembangkan bareng.

Kalau nemu bug atau punya ide fitur baru, langsung aja hubungi aku:

Email: hafiyanajah@gmail.com
GitHub: muhamadalfian20892

Makasih banyak udah nyobain Tunevia. Semoga kalian betah dengerin musik pakai aplikasi ini sama kayak aku menikmati proses bikinnya.

- Muhamad Alfian
