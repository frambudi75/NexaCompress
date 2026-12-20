# Panduan Lengkap NexaCompress (Windows & Linux)

Panduan penggunaan **NexaCompress** (`nxc`, `nxc-gui`, `nxc-service`, dan installer Windows) berdasarkan implementasi saat ini (`v0.9.1`).

---

## 1. Instalasi

### Windows
1. Jalankan `NexaCompress-Setup.exe`.
2. Pilih komponen yang diinginkan:
   - **NexaCompress Core**: memasang `nxc.exe`, `nxc-gui.exe`, dan `nxc-service.exe` ke `%LOCALAPPDATA%\Programs\NexaCompress`.
   - **Explorer Right-Click Menu**: menambahkan submenu klik kanan **NexaCompress** di Windows Explorer dan mengaitkan file `.nxc`.
   - **Desktop & Start Menu Shortcuts**: shortcut ke `nxc-gui.exe`.
   - **Add to User PATH**: agar perintah `nxc` bisa langsung dijalankan dari PowerShell / CMD.

### Linux (Standalone tanpa Docker)
Pastikan toolchain Rust (`1.85+`) sudah terpasang:
```bash
git clone https://github.com/frambudi75/NexaCompress.git
cd NexaCompress
cargo build --release --bin nxc --bin nxc-service
```
Binary hasil build berada di:
- `./target/release/nxc`
- `./target/release/nxc-service`

Pasang ke `/usr/local/bin` agar bisa dipanggil dari mana saja:
```bash
sudo install -m 755 target/release/nxc /usr/local/bin/nxc
sudo install -m 755 target/release/nxc-service /usr/local/bin/nxc-service
```

### Linux (Docker)
Build image dari repository:
```bash
git clone https://github.com/frambudi75/NexaCompress.git
cd NexaCompress
docker build -f docker/Dockerfile -t nexacompress:latest .
```

Menjalankan HTTP service (`nxc-service`) di port `8080`:
```bash
docker run -d --name nxc-service \
  -p 8080:8080 \
  -e NXC_SERVICE_TOKEN="ganti-token-rahasia" \
  -v /srv/data:/data \
  nexacompress:latest
```

Menjalankan perintah CLI (`nxc`) sekali jalan lewat container pada folder `/srv/data`:
```bash
docker run --rm -v /srv/data:/data --entrypoint /usr/local/bin/nxc \
  nexacompress:latest compress /data/backup -o /data/backup.nxc --profile balanced

docker run --rm -v /srv/data:/data --entrypoint /usr/local/bin/nxc \
  nexacompress:latest decompress /data/backup.nxc -o /data/restore --auto
```

---

## 2. Perintah CLI (`nxc`)

Sintaks umum:
```text
nxc compress <input|dir> [-o <output>] [--profile fast|balanced|max] [--policy low|normal|high] [--workers N] [--memory-limit BYTES] [--chunk-size BYTES] [--index]
nxc decompress <input> [-o <output|dir>] [--dir|--auto]
nxc info <input>
nxc test <input>
nxc benchmark <input>
```

### A. Kompresi File & Folder (`compress`)

Jika `-o` tidak diisi, output otomatis disimpan di folder asal dengan akhiran `.nxc`.

**Windows (PowerShell / CMD):**
```powershell
# Kompres file tunggal (otomatis menjadi dokumen.pdf.nxc)
nxc compress C:\data\dokumen.pdf

# Kompres file dengan output dan profil tertentu
nxc compress C:\data\laporan.sql -o C:\backup\laporan.sql.nxc --profile max

# Kompres seluruh folder menjadi 1 file .nxc
nxc compress C:\data\project -o C:\backup\project.nxc --profile balanced
```

**Linux (Bash / Zsh):**
```bash
# Kompres file tunggal (otomatis menjadi /var/log/app.log.nxc)
nxc compress /var/log/app.log

# Kompres dengan profil max + batas resource rendah (hemat CPU & RAM)
nxc compress /srv/backup/db.sql -o /srv/backup/db.sql.nxc --profile max --policy low

# Kompres folder
nxc compress /srv/data/nvr -o /srv/backup/nvr.nxc --profile balanced
```

### B. Opsi Kompresi Penting

| Flag | Nilai | Fungsi |
|---|---|---|
| `--profile` | `fast`, `balanced` (default), `max` | Kecepatan vs rasio kompresi |
| `--policy` | `low`, `normal`, `high` | Kebijakan batas worker & memori |
| `--workers` | Angka (mis. `2`, `4`) | Jumlah thread paralel |
| `--memory-limit` | Byte (mis. `134217728` = 128 MiB) | Batas anggaran memori |
| `--chunk-size` | Byte (default `1048576` = 1 MiB) | Ukuran tiap chunk |
| `--index` | *(tanpa nilai)* | Menyertakan tabel indeks chunk (seekable) |
| `--force` | *(tanpa nilai)* | Izinkan menimpa output yang sudah ada (default: ditolak demi keamanan) |
| `--allow-dir` | Path direktori (bisa diulang) | Batasi akses input/output hanya di dalam direktori yang diizinkan |

### C. Dekompresi / Ekstrak (`decompress`)

Gunakan `--auto` agar `nxc` mendeteksi otomatis apakah `.nxc` berisi file tunggal atau arsip folder. Jika `-o` tidak diisi, hasil disimpan di folder asal.

**Windows (PowerShell):**
```powershell
# Ekstrak otomatis (file atau folder) ke folder asal
nxc decompress C:\backup\project.nxc --auto

# Ekstrak folder ke direktori tujuan tertentu
nxc decompress C:\backup\project.nxc -o C:\restore\project --dir

# Ekstrak file tunggal ke path tertentu
nxc decompress C:\backup\laporan.sql.nxc -o C:\restore\laporan.sql
```

**Linux (Bash):**
```bash
# Ekstrak otomatis ke folder asal
nxc decompress /srv/backup/nvr.nxc --auto

# Ekstrak folder ke direktori tujuan tertentu
nxc decompress /srv/backup/nvr.nxc -o /srv/restore/nvr --dir

# Ekstrak file tunggal
nxc decompress /srv/backup/db.sql.nxc -o /srv/restore/db.sql
```

### D. Cek Info, Verifikasi Integritas, & Benchmark

Berlaku sama di Windows (`nxc`) dan Linux (`nxc`):

```bash
# Lihat metadata container .nxc (jumlah chunk, ukuran asli, payload, digest, index)
nxc info backup.nxc

# Verifikasi integritas penuh (membaca & memeriksa checksum seluruh chunk)
nxc test backup.nxc

# Benchmark profil fast, balanced, dan max pada file contoh
nxc benchmark sample.bin
```

---

## 3. Penggunaan GUI & Klik Kanan di Windows (`nxc-gui.exe`)

- **Klik kanan file atau folder di Windows Explorer -> NexaCompress**:
  - `Compress (Fast) -> .nxc`
  - `Compress (Balanced) -> .nxc`
  - `Compress (Max) -> .nxc`
  - `Open in NexaCompress...`
  - Kompresi dan ekstrak berjalan langsung di folder asal secara senyap tanpa membuka jendela CMD.
- **Klik kanan file `.nxc`**:
  - `Extract here (NexaCompress)` untuk ekstrak langsung ke folder asal tanpa membuka CMD.
- **Double-click file `.nxc` (Preview ala WinRAR)**:
  - Membuka `nxc-gui.exe` dan langsung menampilkan daftar file/folder di dalam arsip beserta ukuran aslinya.
  - Gunakan tombol **Open** untuk membuka satu file lewat folder temp, **Save...** untuk menyimpan satu file tertentu, atau **Extract Here** untuk mengekstrak seluruh isi arsip.

---

## 4. Menjalankan Service HTTP (`nxc-service`)

`nxc-service` menyediakan API HTTP lokal/internal dengan autentikasi token wajib.

| Variabel Lingkungan | Wajib | Default | Keterangan |
|---|---|---|---|
| `NXC_SERVICE_TOKEN` | Ya | *(kosong)* | Token autentikasi Bearer |
| `NXC_BIND_ADDR` | Tidak | `127.0.0.1:8080` | Alamat & port bind |
| `NXC_WORK_DIR` | Tidak | `<temp>/nxc-service` | Direktori kerja sementara |
| `NXC_AUDIT_LOG` | Tidak | *(nonaktif)* | Path file audit log keamanan (JSONL) |

**Windows (PowerShell):**
```powershell
$env:NXC_SERVICE_TOKEN = "ganti-token-rahasia"
$env:NXC_BIND_ADDR = "127.0.0.1:8080"
nxc-service
```

**Linux (Bash):**
```bash
export NXC_SERVICE_TOKEN="ganti-token-rahasia"
export NXC_BIND_ADDR="127.0.0.1:8080"
nxc-service
```

---

## 5. Catatan Penting

- **Media & arsip sudah terkompresi** (`.jpg`, `.mp4`, `.mkv`, `.zip`, `.rar`): data tetap diproses lossless (atau fallback ke `RAW` per chunk jika tidak bisa diperkecil lagi) sehingga byte hasil ekstrak **100% identik** dengan aslinya.
- **Keamanan ekstraksi folder**: `nxc` menolak path traversal (`../`), path absolut, dan symlink di dalam arsip.
