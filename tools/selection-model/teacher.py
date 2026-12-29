import torch
import torch.nn.functional as F
import transformers

TEACHER = dict(pretrained_model_name_or_path="facebook/sam2.1-hiera-large", revision="665f8e2ad61cf5f53d65644ff27c8ee525124610")
INPUT, ANSWER = 1024, 256
MEAN, STD = (0.485, 0.456, 0.406), (0.229, 0.224, 0.225)
ON, OFF, NO_POINT = 1, 0, -10


def on_gpu(image):
    return torch.from_numpy(image.copy()).cuda().permute(2, 0, 1)[None].float() / 255


def crops(layer, squares, side):
    return torch.cat([F.interpolate(layer[:, :, top:bottom, left:right], (side, side), mode="bilinear", antialias=True) for left, top, right, bottom in squares])


def overlap(first, second):
    return (first & second).sum((-1, -2)) / (first | second).sum((-1, -2)).clamp(min=1)


class Teacher:
    def __init__(self):
        self.model = transformers.Sam2Model.from_pretrained(**TEACHER).eval().cuda()

    def views(self, picture, squares):
        mean, std = (picture.new_tensor(values).view(1, 3, 1, 1) for values in (MEAN, STD))
        return (crops(picture, squares, INPUT) - mean) / std

    @torch.inference_mode()
    def read(self, views):
        with torch.autocast("cuda", torch.bfloat16):
            return self.model.get_image_embeddings(views)

    @torch.inference_mode()
    def answer(self, reading, **prompt):
        with torch.autocast("cuda", torch.bfloat16):
            result = self.model(image_embeddings=reading, multimask_output=True, **prompt)
        return result.pred_masks.float(), result.iou_scores.float()
