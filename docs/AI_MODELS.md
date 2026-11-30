# iAi models

Every model of `crates/iai-ai` goes through one module, `model_store`
(`crates/iai-ai/src/model_store/`): ComfyUI-like, a model pack unpacked into a
model folder, or a model dropped there, runs.

## Where models are kept

Looked for, in this order (`model_store/roots.rs`):

1. `<folder of iai.exe>\models` — the portable build's own: link 2 is unpacked
   here;
2. for a build being tried out from `target\` only: `models` in the four
   folders above the exe (the author's workspace models);
3. the folder the user chose (a small drive C keeps them on D), saved as
   `model_folder` in `%APPDATA%\IAI\ai.json`;
4. `%APPDATA%\IAI\models` (`~/.local/share/iai/models` on Linux), where every
   model went before, so a machine in use has nothing to redo;
5. `models` in the working folder.

A model fetched or installed goes to the user's folder when there is one, else
beside the exe when that is a portable build (not under `target\`) and can be
written, else to `%APPDATA%\IAI\models`. The self-update (`src/update.rs`)
replaces only `iai.exe`, `iai_raw.dll` and the symbols beside them: it never
touches `models\`.

The subfolders and file names are those machines in use already have (LaMa and
BiRefNet at the top of the folder, the rest in a subfolder each); none of them
has to be right: every model folder is looked through all the way down.

## How a file is recognised

`model_store/recognize.rs`, three steps:

1. **Its SHA-256 is that of a known model** → «✓ đã kiểm». Hashing reads the
   whole file, so it is done only for a file whose size is a known model's (or,
   for a model the table has not measured yet, whose name or shape is), and
   remembered by path, size and modification time in
   `%APPDATA%\IAI\model-checks.json`: Sapiens2's 1.6 GB is hashed once.
2. **Else its inputs and outputs have the shape of a family the code runs** →
   «✓ tự đặt», the user's own model, run in that family's slots. The shape is
   read from the ONNX protobuf (`model_store/onnx.rs`), seeking past the
   weights instead of loading the model: a 224 MB BiRefNet's header reads in
   about 30 ms. What each family must look like (`family_of`):

   | Family | Slots | Must have |
   |---|---|---|
   | LaMa | Xóa vật thể | inputs `image` [·,3,512,512] and `mask` [·,1,512,512] |
   | BiRefNet | Chọn chủ thể | one input [·,3,1024,1024], a one-channel mask out |
   | PP-OCR rec | Đọc chữ | one input [·,3,48,W], metadata `character`, a 3-D output |
   | YuNet | Tìm mặt | outputs `cls/obj/bbox/kps_8/16/32` |
   | Face Mesh | Điểm mốc mặt | one NHWC input [·,256,256,3], outputs `Identity` (1434 values) and `Identity_1` |
   | BlazePose | Dáng người | input `input_1` [·,256,256,3], outputs `Identity` (195 values), `Identity_1`, `Identity_3` |
   | Sapiens2 seg | Tách vùng | input `pixel_values` [·,3,512,384], output `logits` [·,29,·,·] |
   | Face restore (GFPGAN, RestoreFormer++) | Phục hồi mặt | one input and output [·,3,512,512], fixed |
   | Real-ESRGAN | Làm nét, phóng to | one input [·,3,H,W] of any size, one 3-channel output |

   Every input must be 32-bit float: the adapters feed nothing else.
3. **Else why not**, said plainly: weights not converted to ONNX (`.pth`,
   `.pt`, `.safetensors`, `.ckpt`, `.bin`, `.tflite`, `.task`…), a packed file
   still to unpack, a download that did not finish, a damaged file, the weights
   file a model names missing beside it, half precision, or a shape of no
   family («model khác họ cần bản app mới»).

**The limit to say plainly in the video and the README:** a model of the same
family (a newer Real-ESRGAN, RestoreFormer++ for GFPGAN) is dropped in and
runs; a model of another family needs the app to learn that family, so a new
build. ComfyUI is the same (a new model family needs a new node).

## The table and the author's list

The one table of known models is `model_store/catalog.rs`: feature, family,
file, subfolder, size, SHA-256, licence, whether it may be handed out, which
pack. The code asks it (`ModelId::expected_sha256`, the LaMa, BiRefNet and OCR
hashes all come from there) and `cargo xtask bundle-models` includes it.

`docs/author/models.json` is the author's list: for each model its sources in
order (the model's own author → the author's Google Drive), a page to open by hand, a video. The app reads it
from the public repository like `news.json` (`IAI_MODELS_FEED` names another
place to rehearse), keeps the last copy in `%APPDATA%\IAI\author\models.json`
and has this repository's copy built in. What it reads only adds: sources,
pages, videos, a size not yet measured, and new files for a slot (a new id
with `slot` and `sha256`: «chỉ đường, không phát file», the file a video points
to shows «✓ đã kiểm»). It cannot change a known model's hash, file or licence.
A test checks that the list and the table agree. Places the author has not
filled in are `TODO chủ điền`; the app skips them.

## Fetching

`model_store/fetch.rs`: each source in the list's order until one gives the
file its SHA-256 names; a file that is not it is thrown away and the next
source tried. A download cut short is kept as `<file>.part` and resumed with
HTTP Range the next time. When no source can be reached at all, the message
is «Máy chưa có mạng» (no contact shown); when sources answered with something
else (404, a web page such as Drive's virus-scan page, the wrong file) it is
«Không tải được từ nguồn nào… liên hệ tác giả». A model whose licence is not
cleared for handing out (GFPGAN) is never fetched: its row shows the page and
the video. A Hugging Face token (`HF_TOKEN`) goes to Hugging Face only.

## Installing from a file, and the packs

`model_store/install.rs`: an `.onnx` (with its weights file beside it) or a
`.zip` is recognised as above and copied to its subfolder of the main model
folder; a known model under its own name, the user's own under theirs in its
family's folder (never over another file). The report says what was taken and
what was left, and why.

`cargo xtask bundle-models --from <folder> --out <folder>` builds link 2:
one pack, «Gói model iAi» (`iAi-models.zip`, every model of the table, GFPGAN
included since 03/11), stored, everything in one `models/` folder (unzipped
beside `iai.exe` it is the model folder): the models in their subfolders,
`licenses/`, `README.txt` and `SHA256SUMS.txt`. Only a file whose SHA-256 is in
the table is taken. A model the table has no hash or size for yet is reported
with those of the file found under its name.

## Models

| Folder | File | Feature | Source / licence | In a pack |
|---|---|---|---|---|
| (top) | `lama_fp32.onnx` | Xóa vật thể (Smart Fill, Repair Brush) | Carve/LaMa-ONNX; Apache-2.0 | basic |
| (top) | `birefnet-general-tiny-epoch_232.onnx` | Chọn chủ thể, ảnh thẻ | ZhengPeng7/BiRefNet release v1; MIT | basic |
| `ocr` | `ch_PP-OCRv4_rec_infer.onnx` | Đọc chữ căn cước | PaddleOCR PP-OCRv4 via RapidOCR; Apache-2.0 | basic |
| `face-detector` | `face_detection_yunet_2026may.onnx` | Tìm khuôn mặt | OpenCV Zoo YuNet; MIT | basic |
| `face-mesh` | `face_landmarks_detector.onnx` | Điểm mốc mặt | Google MediaPipe, converted; Apache-2.0 | basic |
| `pose` | `pose_landmarks_detector.onnx` | Dáng người | Google MediaPipe, converted; Apache-2.0 | basic (once its hash is in the table) |
| `sapiens2-seg` | `sapiens2_seg_0.4b_512x384.onnx` + `.onnx.data` | Tách vùng | Meta Sapiens2, exported; Sapiens2 License | portrait |
| `gfpgan` | `GFPGANv1.4.onnx` | Phục hồi mặt | Tencent ARC GFPGAN; third-party terms not cleared | none |
| `realesrgan` | `RealESRGANv3-general-x4v3.onnx` | Làm nét | xinntao Real-ESRGAN; BSD-3-Clause | basic |
| `realesrgan` | `RealESRGAN_x2plus.onnx` | Làm nét (first choice) | xinntao Real-ESRGAN; BSD-3-Clause | basic |
| `realesrgan` | `RealESRGAN_x4plus.onnx` | Phóng to x4 | xinntao Real-ESRGAN; BSD-3-Clause | basic |

Model binaries stay out of Git: some exceed GitHub's per-file limit, and every
artifact remains governed by its upstream terms. A pack carries the licence of
each model it holds.

## Portrait retouch (Image ▸ Chỉnh chân dung…)

The portrait dialog uses two more models from the same model folders. Both are
optional in the sense that the dialog reports what is missing: without the face
mesh it cannot run; without Sapiens2 it falls back to masks drawn from the face
mesh and skin colour, and the hair controls are disabled.

| Directory | File | Purpose | Source / license |
|---|---|---|---|
| `face-mesh` | `face_landmarks_detector.onnx` | 478 face landmarks (MediaPipe Face Mesh V2, incl. irises) | Google `face_landmarker.task`; Apache-2.0 |
| `sapiens2-seg` | `sapiens2_seg_0.4b_512x384.onnx` + `.onnx.data` | 29-class body-part segmentation of a head-and-shoulders crop | Meta `facebook/sapiens2-seg-0.4b`; Sapiens2 License |

SHA-256 of the validated files:

- `face_landmarks_detector.onnx`: `58b89dbbaca1d944bdca16ea3c3a0853c74d473c9b789f76d1ead580e59ed4cd`
- `sapiens2_seg_0.4b_512x384.onnx`: `90b5d000ef43eec947486bcca0d6419412a59336032801b34af4c2f30782e1f9`
- `sapiens2_seg_0.4b_512x384.onnx.data`: `1bb7df2dbb1b0c513cab993282c012065c668090869a8a4a4afcc3dece1f3f93`

- Face mesh: `face_landmarks_detector.tflite` taken from the official
  `face_landmarker.task` bundle and converted with tf2onnx (opset 17). Input
  `[1,256,256,3]` float32 RGB in `[0,1]`; outputs 478 x/y/z landmarks and a
  face-presence score. The converted model differs from the TFLite original by
  at most `0.0002` px. Faces are seeded by YuNet on a 640px overview in three
  orientations (upright, rotated 90° either way); photos of 2000px or more are
  also scanned in 2x2 to 4x4 overlapping tiles so small faces at the back of a
  group photo are found. Each face is cropped square, levelled by the eye line
  with 25% margin, and fitted twice (the second crop from the first fit).
  Against Google's own Python pipeline the landmarks differ by 1.2–2.0% of the
  eye-corner distance on ordinary portraits.
- Sapiens2 seg 0.4B: exported with `scripts/export_sapiens2_seg_onnx.py`
  (PyTorch dynamo exporter, opset 18, fixed `[1,3,512,384]` float32 NCHW,
  ImageNet mean/std) from the Hugging Face checkpoint; ONNX Runtime and
  PyTorch argmax agree on 100% of pixels. Each face gets a 3:4 crop three face
  heights wide, levelled by the eye line. The class odds are softened by about
  one model pixel so outlines scaled back to the photo are smooth. The face
  mesh cross-checks every face: if fewer than 80% of its landmarks land on
  face, lips, teeth, tongue, glasses or hair, that face uses mesh masks only.
  DirectML is tried first; on a 2 GB GPU it cannot load and the CPU takes
  ~1.5 s per face. A dynamic int8 build (450 MB) was tried and rejected: it was
  not faster on CPU and the lip, teeth and hair masks agreed with the float
  model at only 0.63–0.85 IoU.
- Sapiens2 License: commercial use and redistribution are allowed with a copy
  of the license (`licenses/Sapiens2-LICENSE.md`), but not for surveillance,
  biometric processing, identifying people, deepfakes or other listed uses.
  iAi only uses it to decide where skin, hair, lips and teeth are for
  retouching, locally on the user's own photos.

## Current integration status

The current build has these active ONNX adapters. On Windows it first tries
the DirectML execution provider on the high-performance wgpu adapter; session
creation falls back to CPU per model when DirectML is unavailable or
incompatible. DirectML sessions use sequential graph execution and disable ORT
memory patterns as required by the provider.

- Real-ESRGAN General x4v3 selective detail: dynamic float32 NCHW RGB input and
  a 4x output. The runtime expands the detail-mask ROI for context, processes
  256px tiles with 32px overlap, resizes each x4 result back to its source tile,
  normalizes feather weights, locally colour-matches each semantic ROI and only
  then applies the refined semantic/detail mask.
  The official `params` checkpoint from commit
  `a4abfb2979a7bbff3f69f58f58ae324608821e27` was loaded strictly; the worst
  PyTorch/ONNX Runtime max absolute error was `4.77e-6`.
- GFPGAN v1.4 face texture: fixed `[1,3,512,512]` float32 RGB input in
  `[-1,1]` and output in `[0,1]`, exported from the official `params_ema`
  checkpoint at commit `7552a7791caad982045a7bbe5634bbf1cd5c8679`.
  The adapter reuses YuNet's five-point alignment. It does not paste the whole
  generated face: it subtracts a low-pass copy from GFPGAN's output, transfers
  only that high-frequency texture to the aligned source crop, inverse-warps it
  and blends it through the semantic face masks. Protect Identity caps the
  blend amount. PyTorch/ONNX Runtime max absolute error was `4.47e-6`.
- Real-ESRGAN RRDB x2/x4 final upscale: dynamic float32 NCHW models exported
  from the official `RealESRGAN_x2plus` and `RealESRGAN_x4plus` checkpoints
  using the BasicSR RRDBNet contract. Runtime processing is sequential in
  256px tiles with 32px overlap and cross-fades directly into one final RGBA
  buffer, avoiding full-size float accumulation buffers. The x2/x4 maximum
  PyTorch/ONNX Runtime errors were `1.73e-6` and `1.91e-6`. Output is preflighted
  against a 150-million-pixel safety limit; an unsafe request is skipped instead
  of allocating a full-frame Lanczos fallback.
