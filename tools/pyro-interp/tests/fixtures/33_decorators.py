# Stacked decorators on functions, methods, and classes (eval top-down, apply bottom-up)
order = []

def record(tag):
    order.append("eval:" + tag)
    def deco(fn):
        order.append("apply:" + tag)
        def wrapper(*args, **kwargs):
            order.append("call:" + tag)
            return fn(*args, **kwargs)
        return wrapper
    return deco

@record("outer")
@record("inner")
def greet(name, greeting="hi"):
    order.append("body")
    return f"{greeting} {name}"

print(greet("pyro", greeting="hello"))
print("order:", order)

# Stacked class decorators
class_log = []

def cls_tag(tag):
    class_log.append("eval:" + tag)
    def deco(cls):
        class_log.append("apply:" + tag)
        cls.tags = cls.tags + [tag]
        return cls
    return deco

@cls_tag("top")
@cls_tag("bot")
class Item:
    tags = []

    def __init__(self, x):
        self.x = x

    @record("method")
    def double(self):
        return self.x * 2

item = Item(7)
print("item_tags:", item.tags, "double:", item.double())
print("class_log:", class_log)
