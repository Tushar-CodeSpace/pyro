from . import math_ops

def scale_and_bump(x: int) -> int:
    return math_ops.bump(x * 2)
