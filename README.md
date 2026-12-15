# Laptop Setup — Công cụ kiểm tra & cài đặt phần mềm Windows

Công cụ nhỏ gọn (1 file `.exe` độc lập, không cần cài đặt thêm môi trường) giúp kiểm tra nhanh các phần mềm đã cài trên máy sau khi cài lại Windows và tự động tải/cài đặt chỉ với 1 nút bấm.

## ⬇ Tải nhanh cho máy mới cài lại Windows

👉 **[Tải ngay `laptop-setup.exe`](../../raw/main/release/laptop-setup.exe)**

Tải file về máy và mở trực tiếp là dùng được ngay.

---

## ✨ Danh mục phần mềm & Tính năng hiện tại

Hỗ trợ kiểm tra & cài đặt tự động nhiều phần mềm trên cùng một giao diện (hiện tích hợp sẵn **Visual Studio Code** và **Anki**):

- **Nhận diện tức thì (< 20ms)**: Tự động quét qua **Windows Registry**, **Thư mục cài đặt** (`C:\Resources\Applications\...`, `%LOCALAPPDATA%\Programs\...`, `%ProgramFiles%\...`) và **biến môi trường `PATH`**, đồng thời đọc trực tiếp thông tin phiên bản từ `package.json` hoặc PE Version Info (`version.dll`).
- **Tùy chỉnh thư mục cài đặt riêng từng app**: Mặc định điền sẵn `C:\Resources\Applications\Microsoft VS Code` và `C:\Resources\Applications\Anki`, hỗ trợ nút **Chọn...** hoặc **Mặc định**.
- **Cài đặt tự động không cần bấm Next (Silent Install)**:
  - **Visual Studio Code (Inno Setup)**: Tự động bật **Add to PATH** và menu chuột phải **Open with Code**.
  - **Anki (WiX MSI)**: Tự động cài ngầm qua `winget --location` hoặc tải bản `.msi` phát hành mới nhất từ GitHub `ankitects/anki` và chạy `msiexec /qn INSTALLFOLDER=...`.
- **Tự động phát hiện bản mới & Cập nhật 1-click**: Khi mở bản `.exe` cũ trên máy, công cụ tự đối chiếu phiên bản & mã băm (`Git blob SHA-1`) với nhánh `main` trên GitHub; nếu có bản mới sẽ hiện thanh thông báo **`Cập nhật & mở lại ngay`** để tự tải, tráo trực tiếp file `.exe` đang chạy và tự khởi động lại sang bản mới.
- **Chế độ dòng lệnh (`--check`)**: Chạy `laptop-setup.exe --check` để xuất JSON trạng thái toàn bộ danh mục phần mềm.

---

## 📁 Cấu trúc thư mục trong repo

- `release/laptop-setup.exe` — File thực thi đóng gói sẵn để tải trực tiếp từ GitHub.
- `setup-tool/` — Mã nguồn Rust (Win32 API thuần, không phụ thuộc thư viện ngoài).
- `settings.json`, `custom.css` — Cấu hình cá nhân cho Visual Studio Code.

---

## 🛠 Mở rộng thêm ứng dụng mới

1. Mở `setup-tool/src/catalog.rs` và thêm một mục `AppSpec` mới vào mảng `APPS`.
2. Biên dịch lại bản release:

```powershell
cargo build --release --manifest-path setup-tool/Cargo.toml
Copy-Item setup-tool\target\release\laptop-setup.exe release\laptop-setup.exe -Force
```
