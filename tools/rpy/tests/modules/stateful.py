print("stateful init")
VALUE = 10

def bump(n):
    global VALUE
    VALUE += n
    return VALUE

def get_value():
    return VALUE
