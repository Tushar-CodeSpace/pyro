# Decorator runtime errors and stacked error precedence
def ok_deco(fn):
    return fn

def bad_factory(tag):
    raise ValueError("factory_" + tag)

try:
    @ok_deco
    @bad_factory("inner")
    def f1():
        pass
except ValueError as e:
    print("caught_factory:", e)

try:
    @ok_deco
    @42
    def f2():
        pass
except TypeError:
    print("non_callable_fn_deco ok")

try:
    @ok_deco
    @99
    class BadCls:
        pass
except TypeError:
    print("non_callable_cls_deco ok")

try:
    @missing_deco
    def f3():
        pass
except NameError:
    print("missing_deco ok")

# Decorated method whose decorator returns non-callable
try:
    class Holder:
        @123
        def m(self):
            return 1
except TypeError:
    print("non_callable_method_deco ok")
