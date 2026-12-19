from config import HOST, PORT

def health(request):
    return {"status": "ok"}

def version(request):
    return {"version": "2.4.1"}

ROUTES = {
    "/health": health,
    "/version": version,
}

def start():
    return f"{HOST}:{PORT}"
