# Bundled models

All are compiled into the binary with `include_bytes!` (about 54 MB) and run
offline through `tract`. Licence texts are in `licenses/`.

| File (`models/`) | Task | Licence | Bytes | Source | sha256 |
|---|---|---|---|---|---|
| `face_detection_yunet_2023mar.onnx` | face boxes, 5 landmarks | MIT | 232589 | https://huggingface.co/opencv/face_detection_yunet/resolve/main/face_detection_yunet_2023mar.onnx | `8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4` |
| `face_landmarks_detector.tflite` | 478-point face mesh | Apache-2.0 | 2553590 | member of https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/latest/face_landmarker.task (archive sha256 `64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff`) | `c7d54204ce0448474c7f3fa9af494787c0965cbdd6f20fc72867e43046bd43d5` |
| `canonical_face_model.obj` | mesh triangle list | Apache-2.0 | 45999 | https://raw.githubusercontent.com/google-ai-edge/mediapipe/master/mediapipe/modules/face_geometry/data/canonical_face_model.obj | `8bac80443397e113f41a8b565ea72c59390bc031d9defab289dba7bc0c54e618` |
| `pphumanseg_2023mar.onnx` | person mask | Apache-2.0 | 6163938 | https://huggingface.co/opencv/human_segmentation_pphumanseg/resolve/main/human_segmentation_pphumanseg_2023mar.onnx | `552d8a984054e59b5d773d24b9b12022b22046ceb2bbc4c9aaeaceb36a9ddf24` |
| `u2netp.onnx` | salient-subject mask | Apache-2.0 | 4574861 | https://huggingface.co/BritishWerewolf/U-2-Netp/resolve/main/onnx/model.onnx (third-party ONNX export of https://github.com/xuebinqin/U-2-Net) | `309c8469258dda742793dce0ebea8e6dd393174f89934733ecc8b14c76f4ddd8` |
| `movenet_singlepose_lightning.onnx` | 17 body keypoints | Apache-2.0 | 9413268 | https://huggingface.co/Xenova/movenet-singlepose-lightning/resolve/main/onnx/model.onnx (ONNX export of Google's MoveNet) | `1ad4f8d6c2f776a9967db3993c9ca740bc350104f9d37c151dc183fc29a464ad` |
| `yolox_nano.onnx` | 80-class objects | Apache-2.0 | 3659407 | https://github.com/Megvii-BaseDetection/YOLOX/releases/download/0.1.1rc0/yolox_nano.onnx | `c789161ed43c8269fcd4e67c67eeeb4e80c622da2eb296a20bc6007bd18a0b7d` |
| `depth_anything_v2_small_int8.onnx` | monocular relative depth | Apache-2.0 | 27258801 | https://huggingface.co/onnx-community/depth-anything-v2-small/resolve/4472b7362082ad9968fee890ca0f1e5aca36b93d/onnx/model_int8.onnx (ONNX int8 export of https://huggingface.co/depth-anything/Depth-Anything-V2-Small) | `01aa7a23de3f4a0ee1a2bb9997e6918104c85a9f95dea46d27b9b3fb0c6b9001` |

## How each licence was established

- YuNet, PP-HumanSeg: the OpenCV zoo model directory, which holds the weights,
  carries its own LICENSE covering all files in it.
- Face mesh, MoveNet: Google's model cards for the weights state Apache-2.0
  (`https://storage.googleapis.com/mediapipe-assets/Model%20Card%20MediaPipe%20Face%20Mesh%20V2.pdf`,
  `https://storage.googleapis.com/movenet/MoveNet.SinglePose%20Model%20Card.pdf`).
  `licenses/Apache-2.0-movenet.txt` is the standard Apache-2.0 text.
- YOLOX-Nano: weights released as assets of the Apache-2.0 YOLOX repository.
- U2-Netp: weights released by the authors in the Apache-2.0 U-2-Net
  repository; the Hugging Face export is also tagged Apache-2.0.
- Depth Anything V2 Small: the authors' README states "Depth-Anything-V2-Small
  model is under the Apache-2.0 license" (the Base, Large and Giant weights are
  CC-BY-NC-4.0 and must not be used). Their Hugging Face weights repository and
  the ONNX export are both tagged `apache-2.0`.
  `licenses/Apache-2.0-depth-anything-v2.txt` is the LICENSE file of
  https://github.com/DepthAnything/Depth-Anything-V2.

The licences cover the weights as published. The training sets (WIDER FACE,
COCO, DUTS and others) have their own terms for the *data*, which is not
distributed here; a commercial release may want that reviewed.

Depth variants tried: fp32 (99 MB, too large to commit), fp16 (did not finish
preparing in `tract` within 5 minutes), uint8 and q4 (run, but agree less with
fp32 than int8 does).

Not used: Ultralytics YOLO (AGPL). MediaPipe selfie segmentation is Apache-2.0
but `tract` cannot load its custom `Convolution2DTransposeBias` op.

When distributing the app, ship the texts in `licenses/` with it.
