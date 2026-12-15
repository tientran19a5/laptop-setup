# Laptop Setup — Công cụ kiểm tra & cài đặt phần mềm Windows

Công cụ nhỏ gọn (1 file `.exe` độc lập, không cần cài đặt thêm môi trường) giúp kiểm tra nhanh các phần mềm đã cài trên máy sau khi cài lại Windows và tự động tải/cài đặt chỉ với 1 nút bấm.

## ⬇ Tải nhanh cho máy mới cài lại Windows

👉 **[Tải ngay `laptop-setup.exe`](../../raw/main/release/laptop-setup.exe)**

Tải file về máy và mở trực tiếp là dùng được ngay.

---

## ✨ Tính năng hiện tại (MVP: Visual Studio Code)

- **Nhận diện tức thì (< 20ms)**: Tự động quét qua **Windows Registry**, **Thư mục cài đặt** (`C:\Resources\Applications\Microsoft VS Code`, `%LOCALAPPDATA%\Programs\Microsoft VS Code`, `%ProgramFiles%\Microsoft VS Code`) và **biến môi trường `PATH`**.
- **Hiển thị đầy đủ thông tin**: Trạng thái (Đã cài đặt / Chưa cài đặt), phiên bản hiện tại, nguồn nhận diện và đường dẫn thư mục cài đặt.
- **Tùy chỉnh thư mục cài đặt**: Mặc định điền sẵn `C:\Resources\Applications\Microsoft VS Code`, hỗ trợ nút **Chọn...** để chọn thư mục khác hoặc **Mặc định** để dùng đường dẫn chuẩn của Windows.
- **Cài đặt tự động không cần bấm Next (Silent Install)**:
  - Tự động bật **Add to PATH** và menu chuột phải **Open with Code** cho file/thư mục.
  - Ưu tiên dùng **Winget**, tự động chuyển sang **tải trực tiếp từ trang chủ Microsoft** nếu Windows mới cài chưa có Winget.
- **Chế độ dòng lệnh (`--check`)**: Chạy `laptop-setup.exe --check` để xuất JSON trạng thái cài đặt.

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
