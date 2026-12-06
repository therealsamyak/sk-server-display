# Bundled models

The app embeds one model for camera sleep. Detection runs on the CPU of this device. The app does not download models.

## YOLOX-Nano person detector

| Field | Value |
| --- | --- |
| File | `yolox-nano.onnx` |
| Use | Checks camera frames for COCO class 0, "person" |
| Source | [YOLOX release 0.1.1rc0](https://github.com/Megvii-BaseDetection/YOLOX/releases/tag/0.1.1rc0), asset `yolox_nano.onnx` |
| Project | [Megvii-BaseDetection/YOLOX](https://github.com/Megvii-BaseDetection/YOLOX) |
| Copyright | Copyright (c) 2021-2022 Megvii Inc. |
| License | Apache License 2.0. See [LICENSE-YOLOX](LICENSE-YOLOX). |
| Changes | None. The file is the unmodified release asset. |
| SHA-256 | `c789161ed43c8269fcd4e67c67eeeb4e80c622da2eb296a20bc6007bd18a0b7d` |

The YOLOX repository has no `NOTICE` file. Each GitHub release includes `LICENSE-YOLOX` next to the executables, because every executable embeds the model. While camera detection is on, the **Sleep** tab credits YOLOX-Nano and links to the upstream license at that commit. `LICENSE-YOLOX` is a copy of the repository license at commit `6ddff4824372906469a7fae2dc3206c7aa4bbaee`.
