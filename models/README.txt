iAi — Thư mục model AI
======================

Giải nén gói model vào đây (thư mục "models" nằm cạnh iai.exe). Để trong thư mục
con nào, đặt tên file gì cũng được: app tự quét và nhận ra từng model.

Xem model nào đã có, còn thiếu: mở iAi, Help ▸ Model AI…
- "đã kiểm": file đúng bản chuẩn (khớp mã kiểm).
- "tự đặt": model cùng loại bạn tự tải về (ví dụ một bản Real-ESRGAN mới), app
  dùng được.
- "thiếu": chưa có — bấm "Tải" (app tự tải và kiểm) hoặc "Mở link tải".
- File không dùng được (ví dụ .pth, .safetensors chưa chuyển sang ONNX) được ghi
  rõ lý do trong cửa sổ đó.

Cài model từ file: Help ▸ Model AI… ▸ "Cài model từ file…", hoặc kéo thả file
.onnx / .zip vào cửa sổ iAi.

App cũng đọc model ở %APPDATA%\IAI\models\ (máy đã dùng từ trước không phải làm
lại).

QUAN TRỌNG: bạn tự chịu trách nhiệm về giấy phép sử dụng của model tự tải về
(nhất là khi dùng cho mục đích thương mại). Giấy phép của các model trong gói
nằm ở thư mục licenses\ của gói.
