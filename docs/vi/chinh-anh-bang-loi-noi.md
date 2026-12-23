# Chỉnh ảnh bằng lời nói: "ai cũng nấu được"

Bạn không cần biết histogram, curve hay mask là gì. Bạn mở ảnh, nói điều mình muốn, và Claude
hoặc Codex (đã nối với MagicPic) làm việc như một người làm ảnh cẩn thận: nhìn trước, hiểu ảnh nói
về điều gì, giữ lại những gì quan trọng, chỉnh ít, nhìn lại, bớt đi chỗ thừa, rồi kể cho bạn bằng
lời dễ hiểu.

Nếu chưa nối: xem [cài đặt và kết nối](cai-dat-va-ket-noi.md). Phần kỹ thuật bằng tiếng Anh:
[`docs/photographic-intelligence.md`](../photographic-intelligence.md).

## 1. Bắt đầu bằng một câu

> Mở ảnh `me-ben-cua-so.jpg` rồi làm cho đẹp hơn giúp mình.

Vậy là đủ. Agent sẽ tự hỏi lại nếu câu trả lời của bạn làm thay đổi tấm ảnh mà nhìn ảnh không
đoán được. Cuối cùng bạn nhận được:

- ảnh đã chỉnh (`.jpg` hoặc `.png`) để gửi, đăng, in;
- file `.pcraft` còn nguyên từng lớp để sửa tiếp hôm khác;
- vài câu giải thích: đã đổi gì, đã giữ gì, bạn có thể xin thêm gì.

**Ảnh gốc của bạn không bị ghi đè.** MagicPic từ chối lưu trùng tên một ảnh đã có sẵn trong thư
mục; nó chỉ thay ảnh đó khi chính bạn yêu cầu.

## 2. Ba cách làm việc

| Bạn nói | Agent làm |
|---|---|
| "Cứ làm đi." / "Đẹp là được." | Lặng lẽ làm, đưa kết quả kèm hai ba câu |
| "Cho mình xem vài hướng." | Đặt hai đến bốn hướng khác hẳn nhau cạnh ảnh gốc, mỗi hướng một câu; bạn chọn hoặc trộn. Không chấm điểm, không xếp hạng |
| "Chỉ mình với, mình muốn học." | Mỗi lần một ý, luôn trên chính ảnh của bạn: chỉ vào một chỗ, hỏi bạn thấy gì, cho xem, rồi mới gọi tên thuật ngữ |

## 3. Nói sao cũng được

| Bạn nói | Thường được hiểu là | Agent tránh |
|---|---|---|
| "Ảnh tối quá." | Khuôn mặt hoặc nhân vật chính tối quá | Kéo sáng cả buổi tối thành ban ngày |
| "Nổi bật hơn." | Tách chủ thể khỏi phần còn lại | Tăng màu cả ảnh |
| "Tự nhiên thôi nhé." | Ít thay đổi, giữ kết cấu da, giữ màu da | Coi là "không cần chỉnh" |
| "Bớt lại một chút." | Giảm mọi thay đổi, giữ nguyên hướng | Làm lại từ đầu |
| "Ảnh đẹp nhưng da hơi giả, giữ màu như vậy và trả lại texture da tự nhiên." | Chỉ giảm đúng phần đã làm mịn da | Đụng tới màu |
| "Ấm hơn." | Đổi màu của ánh sáng, giữ da | Phủ cam lên tất cả |
| "Như phim." | Vùng sáng dịu, ít màu, màu có quan hệ với nhau | Mặc định xanh lơ và cam |
| "Xóa cái này." | Lấp chỗ đó trên một lớp riêng | Xóa lặng lẽ trong ảnh tư liệu |
| "Tấm nào đẹp nhất?" | Mỗi tấm làm được gì, tấm nào hợp mục đích của bạn | Chấm điểm |

Cứ nói thẳng khi chưa ưng. Agent sửa đúng chỗ bạn nói và cho biết những gì được giữ nguyên.

## 4. Những điều được giữ

- **Con người vẫn là chính họ.** Không tự làm trắng da, bóp mặt, phóng mắt, xóa nốt ruồi. Nếu
  chính bạn yêu cầu cho ảnh của mình, agent nói rõ điều đó thay đổi gì.
- **Bóng tối, mờ, hạt, sắc ấm, khoảng trống có thể là chủ ý.** Bạn nói "đừng làm sáng, mình thích
  nó tối" thì phần kiểm tra ghi nhận là chấp nhận, không báo lỗi nữa.
- **Ảnh đã đẹp thì có thể để yên.** "Không cần chỉnh, vì…" cũng là một kết quả.
- **Ảnh tư liệu, báo chí:** không thêm, không bớt vật thể.

## 5. Các việc hay gặp

**Chọn ảnh từ một thư mục nhiều tấm** (chế độ không cần mở app)

> Trong thư mục `da-lat` có 60 tấm. Chọn giúp mình khoảng 10 tấm để làm album gia đình, nói lý do.

Agent xem từng trang ảnh nhỏ, gom các tấm chụp liền nhau, mở lớn để so mắt và khoảnh khắc, rồi
ghi lựa chọn kèm lý do vào **một file mới**. Không tấm nào bị xóa, di chuyển hay đổi tên.

**Cả bộ ảnh cho đồng điệu**

> Ba tấm này chụp ở ba chỗ sáng khác nhau, chỉnh cho đi chung với nhau.

Đi chung nghĩa là cùng một ý, không phải cùng một bộ số: ảnh chụp trong nhà vẫn là trong nhà.

**Cắt ảnh**

> Cắt dọc 4:5 để đăng Instagram.

Agent đưa vài khung, nói mỗi khung giữ gì và bỏ gì, không cắt qua phần bạn muốn giữ. Phần bị cắt
vẫn còn trong file `.pcraft`, lấy lại được.

**Đen trắng**

> Chuyển đen trắng, cho xem hai kiểu.

Hai kiểu khác nhau ở chỗ mỗi màu thành sáng hay tối, không phải chỉ bỏ màu.

**Gửi ảnh mà không lộ nơi chụp**

> Xuất cho mình tấm này để đăng, bỏ vị trí chụp đi.

Máy ảnh và điện thoại hay ghi tọa độ vào ảnh. Agent xuất bản sao không có vị trí (hoặc không có
thông tin máy ảnh nào), rồi mở lại để kiểm tra. Bản sao luôn mang tên mới, không bao giờ ghi đè ảnh
của bạn. Biển tên đường trong hình, hay địa chỉ bạn tự gõ trong lời chú thích, thì vẫn còn đó: hãy
tự nhìn lại trước khi gửi.

## 6. Khi agent không nhìn được ảnh

Một số kết nối không cho agent xem hình. Khi đó agent phải nói thẳng. Nó vẫn đo được độ sáng, màu,
độ nét và làm được việc bạn chỉ định, nhưng **bạn** là người nhìn và quyết định. MagicPic không
cho ghi "đã thấy" một điều chưa được xem.

## 7. Sở thích của bạn

Bạn có thể nói "nhớ giúp là mình thích ảnh hơi ấm". Agent phải hỏi bạn đồng ý rồi mới nhớ. Bạn
xem, sửa, xóa hoặc xuất phần ghi nhớ này bất cứ lúc nào. Nó chỉ nằm trong phiên làm việc đang mở,
trừ khi bạn xuất ra file. Không lưu khuôn mặt, không lưu ảnh.

## 8. Riêng tư

MagicPic không gửi ảnh đi đâu. Nhưng nếu bạn dùng một agent chạy trên đám mây, thì những hình nó
xin xem sẽ đến nhà cung cấp agent đó. Với ảnh rất riêng tư, hãy cân nhắc điều này trước.

## 9. Giới hạn thật

- MagicPic không "hiểu" ảnh. Người hiểu là agent, và agent có thể nhìn nhầm. Hãy nói khi nó nhầm.
- Vùng chọn tự động "chủ thể" và "bầu trời" chỉ là phỏng đoán theo độ tương phản và màu.
- Nét bị mất vì rung máy hay lấy nét sai thì không lấy lại được. Vùng trắng xóa cũng vậy.
- Xóa vật thể là lấp bằng phần xung quanh. Vật lớn trên nền phức tạp sẽ để lại dấu.
- Chưa có khảo sát với người xem để nói rằng ảnh chỉnh theo cách này được thích hơn. Cách làm một
  khảo sát công bằng: [`docs/photographic-intelligence-evaluation.md`](../photographic-intelligence-evaluation.md).
