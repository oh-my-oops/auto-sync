# Requirements: Anh muốn làm app đa sync share đa nền tảng như clipboard và file local như ai…

## Introduction

AutoSync là app đồng bộ clipboard (text, ảnh) và gửi file/thư mục giữa các máy của cùng một người, chạy trên macOS, Linux, Windows và Android, qua mạng LAN hoặc Tailscale. Mục tiêu chính là **luôn tìm thấy máy** (kể cả khi multicast bị chặn hoặc khác mạng) và không giới hạn tính năng — hai điểm yếu của LocalSend / CrossPaste.

<!-- UI: yes when the feature adds or changes a screen (the design step then includes a drawing). -->
UI: yes

## Requirements

### Requirement 1: Danh tính thiết bị và lưu trữ

**User Story:** As a người dùng, I want mỗi máy có danh tính cố định và nhớ cấu hình, so that máy khác nhận ra nó sau khi khởi động lại.

#### Acceptance Criteria

1. WHEN app khởi động lần đầu THE SYSTEM SHALL tạo chứng chỉ TLS tự ký, lưu vào thư mục dữ liệu app và lấy SHA-256 của chứng chỉ làm `device_id`.
2. WHEN app khởi động lại THE SYSTEM SHALL dùng lại đúng chứng chỉ và `device_id` đã lưu.
3. WHEN chưa có `config.json` THE SYSTEM SHALL dùng giá trị mặc định: tên máy = hostname, cổng 47820, thư mục nhận = Downloads, sync clipboard bật, tự nhận file từ máy đã ghép đôi bật, `max_clip_bytes` 20 MiB, `history_limit` 200, dò qua Tailscale bật.
4. WHEN cấu hình hoặc danh sách máy đã ghép đôi thay đổi THE SYSTEM SHALL ghi xuống đĩa ngay để lần khởi động sau đọc lại được.
5. WHEN cổng đã cấu hình đang bị chương trình khác chiếm THE SYSTEM SHALL chạy server trên một cổng trống khác và quảng bá cổng đó trong mọi thông điệp dò máy và `/v1/hello`.

### Requirement 2: Dò thiết bị đáng tin cậy

**User Story:** As a người dùng, I want các máy của tôi luôn thấy nhau dù router chặn multicast, khác VLAN hay đang ở mạng khác qua Tailscale, so that tôi không gặp lỗi "không thấy thiết bị" như LocalSend.

#### Acceptance Criteria

1. WHEN app đang chạy THE SYSTEM SHALL quảng bá và dò máy qua mDNS dịch vụ `_autosync._tcp.local`.
2. WHEN app đang chạy THE SYSTEM SHALL gửi gói UDP broadcast mỗi 5 giây tới `255.255.255.255` và địa chỉ broadcast của từng subnet, và lắng nghe gói broadcast từ máy khác.
3. WHEN có máy đã ghép đôi THE SYSTEM SHALL gọi `GET /v1/hello` mỗi 10 giây tới mọi địa chỉ đã biết của máy đó, không cần multicast hay broadcast.
4. WHEN máy đang chạy có lệnh `tailscale` và tùy chọn dò qua Tailscale bật THE SYSTEM SHALL đọc `tailscale status --json`, lấy IP Tailscale của các máy đang online và gọi `/v1/hello` tới từng máy.
5. WHEN người dùng nhập một địa chỉ IP (có hoặc không kèm cổng) hoặc tên MagicDNS THE SYSTEM SHALL gọi `/v1/hello` tới địa chỉ đó và hiển thị máy tìm được.
6. WHEN hai máy trao đổi `/v1/hello` THE SYSTEM SHALL gửi kèm danh sách mọi địa chỉ của mình (IP LAN, IP Tailscale) và bên nhận SHALL lưu các địa chỉ đó vào danh sách địa chỉ đã biết của máy đã ghép đôi (tối đa 16 địa chỉ, mới nhất trước).
7. WHEN một địa chỉ thuộc dải 100.64.0.0/10 hoặc fd7a:115c:a1e0::/48 THE SYSTEM SHALL đánh dấu kết nối là Tailscale, còn lại là LAN.
8. WHEN một máy trả lời được qua cả LAN và Tailscale THE SYSTEM SHALL chọn đường LAN để gửi dữ liệu.
9. WHEN một máy đã ghép đôi không trả lời 3 lần hello liên tiếp THE SYSTEM SHALL đánh dấu máy đó offline và vẫn tiếp tục thử lại định kỳ.
10. WHEN một nguồn dò máy không khởi động được (ví dụ không mở được socket mDNS, không có lệnh `tailscale`) THE SYSTEM SHALL tắt riêng nguồn đó, ghi lại lý do và các nguồn còn lại vẫn chạy.

### Requirement 3: Ghép đôi và bảo mật

**User Story:** As a người dùng, I want chỉ các máy tôi đã ghép đôi mới gửi được clipboard và file cho nhau, so that người lạ trong cùng Wi‑Fi không đọc hay đẩy dữ liệu vào máy tôi.

#### Acceptance Criteria

1. WHEN máy A gửi yêu cầu ghép đôi tới máy B THE SYSTEM SHALL hiển thị trên cả hai máy cùng một mã 6 chữ số tính từ fingerprint chứng chỉ của hai máy và hai số ngẫu nhiên mới của lần ghép đôi đó (máy B cam kết số của mình trước khi biết số của máy A).
2. WHEN người dùng xác nhận mã trên máy A và bấm Đồng ý trên máy B THE SYSTEM SHALL lưu máy kia (tên, nền tảng, chứng chỉ, địa chỉ) vào danh sách đã ghép đôi trên cả hai máy; chỉ một bên đồng ý thì không bên nào lưu gì.
3. WHEN người dùng bấm Từ chối hoặc không trả lời trong 60 giây THE SYSTEM SHALL hủy yêu cầu ghép đôi và không lưu gì.
4. WHEN máy chưa ghép đôi gọi `/v1/clip` hoặc bất kỳ endpoint `/v1/transfers` nào THE SYSTEM SHALL trả `403` và không xử lý dữ liệu.
5. WHEN hai máy kết nối THE SYSTEM SHALL dùng TLS 1.3 có xác thực cả hai chiều.
6. WHEN một máy xưng `device_id` đã ghép đôi nhưng chứng chỉ không khớp chứng chỉ đã lưu THE SYSTEM SHALL từ chối kết nối và hiển thị cảnh báo chứng chỉ lạ.
7. WHEN người dùng bỏ ghép đôi một máy THE SYSTEM SHALL xóa máy đó khỏi danh sách và từ chối dữ liệu từ máy đó từ lúc này.
8. WHEN desktop hiển thị mã QR ghép đôi và máy Android quét mã đó THE SYSTEM SHALL kết nối thẳng tới địa chỉ trong QR, kiểm tra fingerprint khớp QR rồi chạy bước so mã 6 số.

### Requirement 4: Đồng bộ clipboard

**User Story:** As a người dùng, I want copy trên máy này là dán được trên máy kia, so that tôi không phải tự gửi đoạn text hay ảnh chụp màn hình.

#### Acceptance Criteria

1. WHEN sync clipboard bật và nội dung clipboard (text hoặc ảnh) trên desktop thay đổi THE SYSTEM SHALL gửi nội dung mới tới mọi máy đã ghép đôi đang online trong vòng 1 giây.
2. WHEN nhận một clipboard item từ máy đã ghép đôi THE SYSTEM SHALL ghi nội dung đó vào clipboard của máy nhận.
3. WHEN clipboard thay đổi do chính app vừa ghi nội dung nhận được THE SYSTEM SHALL không gửi nội dung đó đi tiếp (không tạo vòng lặp).
4. WHEN nhận một clipboard item có `id` đã từng nhận THE SYSTEM SHALL bỏ qua item đó.
5. WHEN gửi clipboard mà một máy đã ghép đôi đang offline THE SYSTEM SHALL giữ lại item mới nhất cho máy đó và gửi khi máy đó online lại, bỏ các item cũ hơn.
6. WHEN nội dung clipboard lớn hơn `max_clip_bytes` THE SYSTEM SHALL không gửi và báo trên UI "quá lớn — hãy gửi dạng file".
7. WHEN sync clipboard tắt THE SYSTEM SHALL không gửi và không ghi clipboard tự động.
8. WHEN đọc hoặc ghi clipboard bị lỗi liên tục trong 30 giây THE SYSTEM SHALL báo lỗi một lần trên UI và tiếp tục thử ở các lần sau.
9. WHEN người dùng bấm "Gửi clipboard" (nút trong app, Quick Settings tile trên Android) THE SYSTEM SHALL đọc clipboard hiện tại và gửi tới mọi máy đã ghép đôi đang online.
10. WHEN app Android được đưa lên foreground THE SYSTEM SHALL đọc clipboard và gửi đi nếu nội dung khác lần gửi trước.

### Requirement 5: Lịch sử clipboard

**User Story:** As a người dùng, I want xem và copy lại các clipboard trước đó, so that tôi lấy lại được thứ đã copy bị ghi đè.

#### Acceptance Criteria

1. WHEN có clipboard item mới (gửi đi hoặc nhận về) THE SYSTEM SHALL lưu item đó vào lịch sử kèm máy gốc và thời điểm.
2. WHEN số item trong lịch sử vượt `history_limit` THE SYSTEM SHALL xóa các item cũ nhất.
3. WHEN người dùng chọn một item trong lịch sử THE SYSTEM SHALL ghi item đó vào clipboard của máy hiện tại.
4. WHEN app khởi động lại THE SYSTEM SHALL vẫn hiển thị lịch sử đã lưu.

### Requirement 6: Gửi file và thư mục

**User Story:** As a người dùng, I want gửi file hoặc cả thư mục sang máy khác như AirDrop, so that tôi không phải dùng USB hay chat app.

#### Acceptance Criteria

1. WHEN người dùng chọn file/thư mục và một máy đã ghép đôi đang online THE SYSTEM SHALL gửi đề nghị kèm tên, đường dẫn tương đối, dung lượng và BLAKE3 của từng file.
2. WHEN nhận đề nghị từ máy đã ghép đôi và "tự nhận file" bật THE SYSTEM SHALL nhận ngay không hỏi.
3. WHEN nhận đề nghị và "tự nhận file" tắt THE SYSTEM SHALL hỏi người dùng Nhận / Từ chối, và báo `Rejected` cho bên gửi nếu từ chối.
4. WHEN nhận file THE SYSTEM SHALL ghi vào `<thư mục nhận>/AutoSync/<đường dẫn tương đối>`, giữ nguyên cấu trúc thư mục.
5. WHEN file đích đã tồn tại THE SYSTEM SHALL đặt tên mới thêm ` (1)`, ` (2)`… thay vì ghi đè.
6. WHEN đường dẫn tương đối chứa `..`, là đường dẫn tuyệt đối hoặc chứa ký tự cấm trên Windows THE SYSTEM SHALL từ chối cả đề nghị với `400`.
7. WHEN tổng dung lượng đề nghị lớn hơn dung lượng trống của ổ nhận THE SYSTEM SHALL từ chối với lỗi hết dung lượng.
8. WHEN đang truyền THE SYSTEM SHALL cập nhật tiến độ (byte đã xong / tổng, tốc độ) cho cả bên gửi và bên nhận.
9. WHEN một bên bấm Hủy THE SYSTEM SHALL dừng truyền ở cả hai bên và xóa file `.part` dở dang.

### Requirement 7: Gửi tiếp khi đứt và kiểm tra toàn vẹn

**User Story:** As a người dùng, I want file lớn tự gửi tiếp khi mạng chập chờn, so that tôi không phải gửi lại từ đầu.

#### Acceptance Criteria

1. WHEN đang nhận file THE SYSTEM SHALL ghi vào file `<tên>.part` và chỉ đổi thành tên thật sau khi BLAKE3 khớp.
2. WHEN kết nối bị đứt giữa chừng THE SYSTEM SHALL chuyển trạng thái `Paused` và tự thử lại với thời gian chờ tăng dần 1s, 2s, 4s… tối đa 30s, trong tối đa 10 phút.
3. WHEN nối lại được THE SYSTEM SHALL hỏi bên nhận số byte đã có và gửi tiếp từ đúng vị trí đó.
4. WHEN đường LAN mất nhưng Tailscale còn (hoặc ngược lại) THE SYSTEM SHALL gửi tiếp qua đường còn lại với cùng `transfer_id`.
5. WHEN BLAKE3 của file nhận được không khớp THE SYSTEM SHALL xóa file `.part`, gửi lại file đó từ đầu một lần, và nếu vẫn sai SHALL chuyển `Failed`.
6. WHEN hết 10 phút mà chưa nối lại được THE SYSTEM SHALL chuyển `Failed` và báo trên UI.

### Requirement 8: App desktop (macOS, Linux, Windows)

**User Story:** As a người dùng desktop, I want app chạy ngầm và gửi file bằng kéo thả, so that sync luôn hoạt động mà không chiếm chỗ trên màn hình.

#### Acceptance Criteria

1. WHEN người dùng đóng cửa sổ THE SYSTEM SHALL ẩn app xuống khay hệ thống (tray) và vẫn chạy sync.
2. WHEN người dùng bấm icon tray THE SYSTEM SHALL mở lại cửa sổ; menu tray SHALL có mục Thoát.
3. WHEN tùy chọn "Chạy khi đăng nhập" bật THE SYSTEM SHALL tự khởi động app khi người dùng đăng nhập hệ điều hành.
4. WHEN người dùng kéo thả file/thư mục lên một máy trong danh sách THE SYSTEM SHALL gửi tới máy đó.
5. WHEN cài đặt trên Windows THE SYSTEM SHALL thêm luật firewall cho phép TCP và UDP cổng 47820.
6. WHEN nhận file xong THE SYSTEM SHALL hiện thông báo hệ thống có nút mở thư mục chứa file.

### Requirement 9: App Android

**User Story:** As a người dùng Android, I want nhận clipboard/file khi app chạy nền và gửi từ menu Share, so that dùng tiện như trên máy tính.

#### Acceptance Criteria

1. WHEN tùy chọn "Chạy nền" bật THE SYSTEM SHALL chạy foreground service có thông báo thường trực để server và dò máy tiếp tục chạy khi app không mở.
2. WHEN người dùng chia sẻ file, ảnh hoặc text từ app khác vào AutoSync THE SYSTEM SHALL mở màn chọn máy và gửi tới máy được chọn.
3. WHEN người dùng bấm Quick Settings tile "Gửi clipboard" THE SYSTEM SHALL gửi clipboard hiện tại tới mọi máy đã ghép đôi đang online.
4. WHEN app chạy trên Android THE SYSTEM SHALL tự đọc IP Tailscale (100.x) của máy từ network interface và đưa vào danh sách địa chỉ quảng bá.
5. WHEN nhận clipboard trên Android THE SYSTEM SHALL ghi vào clipboard và hiện thông báo ngắn.

### Requirement 10: Giao diện

**User Story:** As a người dùng, I want giao diện đơn giản thấy ngay máy nào online và đang truyền gì, so that dùng được không cần hướng dẫn.

#### Acceptance Criteria

1. WHEN mở màn Thiết bị THE SYSTEM SHALL hiển thị máy đã ghép đôi với tên, nền tảng, trạng thái online/offline và nhãn LAN hoặc Tailscale, cùng danh sách máy lạ tìm thấy gần đây.
2. WHEN trạng thái máy thay đổi THE SYSTEM SHALL cập nhật màn Thiết bị trong vòng 1 giây mà không cần tải lại.
3. WHEN có yêu cầu ghép đôi đến THE SYSTEM SHALL hiện hộp thoại có tên máy, mã 6 số và nút Đồng ý / Từ chối.
4. WHEN mở màn Clipboard THE SYSTEM SHALL hiển thị lịch sử mới nhất trước, có xem trước text/ảnh, máy gốc và thời gian.
5. WHEN mở màn Truyền file THE SYSTEM SHALL hiển thị các lượt gửi/nhận với tiến độ, tốc độ, trạng thái, nút Hủy và nút Mở thư mục khi xong.
6. WHEN mở màn Cài đặt THE SYSTEM SHALL cho sửa tên máy, thư mục nhận, bật/tắt sync clipboard, tự nhận file, giới hạn lịch sử, chạy nền/khi đăng nhập, và hiển thị cổng đang dùng cùng trạng thái từng nguồn dò máy.
7. WHEN người dùng lưu cài đặt THE SYSTEM SHALL áp dụng ngay không cần khởi động lại app.
