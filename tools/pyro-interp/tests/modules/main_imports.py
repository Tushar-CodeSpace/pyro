import math_ops
import math_ops as mo
from math_ops import add, mul as multiply
import stateful
from stateful import bump

# Local VALUE must NOT interfere with stateful.VALUE
VALUE = 999

print(math_ops.add(2, 3), mo.mul(4, 5), add(10, 20), multiply(3, 7))
print("pi:", math_ops.PI_APPROX)

# Re-importing must hit cache (stateful init prints only once)
import stateful as s2
print("bump:", bump(5), stateful.get_value(), s2.VALUE, "local:", VALUE)
