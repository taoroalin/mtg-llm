from fastapi import Body, FastAPI, WebSocket, Request, HTTPException
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import JSONResponse, Response, RedirectResponse
from fastapi.staticfiles import StaticFiles
from typing import Optional, Set
import trio
from contextlib import asynccontextmanager
from game_master import GameMaster
import card_images
import comprehensive_rules
import decklist
import game_state
import agents
import image_generation
import scryfall
import random
import os
import uuid
from pathlib import Path
import json
import anyio

@asynccontextmanager
async def lifespan(app: FastAPI):
    async with anyio.create_task_group() as task_group:
        app.state.task_group = task_group
        yield

app = FastAPI(lifespan=lifespan)

# The web app is served by its own dev server, so every route it calls is
# cross-origin. Doing this once here replaces the per-route header juggling.
app.add_middleware(
    CORSMiddleware,
    allow_origins=["*"],
    allow_methods=["*"],
    allow_headers=["*"],
)

# Mount static files for cached images
os.makedirs("cache_images", exist_ok=True)
app.mount("/cached-images", StaticFiles(directory="cache_images"), name="cached-images")

DEFAULT_DECK = "Boros Energy"


def load_deck(name: Optional[str]) -> game_state.DeckList:
    """Load a deck by name, whatever format it is stored in.

    Goes through `decklist` rather than reading JSON directly so a deck can be
    a plain list of card names in a text file, and so an unknown card name
    fails here with a suggestion instead of at shuffle time.
    """
    available = decklist.available_decks()
    if not name:
        name = DEFAULT_DECK if DEFAULT_DECK in available else (random.choice(available) if available else None)
    if name is None:
        raise HTTPException(status_code=503, detail="No decks in assets/example_decks")
    return decklist.load(name).to_decklist()


class GameStateWebSocket:
    def __init__(self, game_id: str, deck_names: Optional[list[str]] = None):
        print("\n" + "="*50)
        print("       STARTING NEW MAGIC GAME")
        print("="*50 + "\n")
        self.active_connections: Set[WebSocket] = set()
        generation_settings = {
            "model": "claude-sonnet-4-20250514",
            "temperature": 1,
            "max_completion_tokens": 4000
        }
        deck_names = deck_names or [None, None]
        decks = [load_deck(deck_name) for deck_name in deck_names[:2]]
        new_state = game_state.GameState.init_from_decklists(decks)
        # Pull the art down before the first turn so the board does not fill in
        # card by card while the players are already acting.
        for deck in decks:
            card_images.prefetch(deck.mainboard.keys(), size="small")
        print(new_state.model_dump_json(indent=2))
        new_agents = [
            agents.NaiveAgent(generation_settings=generation_settings), 
            agents.NaiveAgent(generation_settings=generation_settings)
        ]
        self.game_master = GameMaster(game_id=game_id, game_state=new_state, agents=new_agents, generation_settings=generation_settings)
        
        self.n_steps_since_last_broadcast = 0
        self.is_killed = False
        
    async def game_loop(self):
        while self.game_master.winner is None:
            if self.is_killed:
                return
            await self.broadcast_state()
            await self.game_master.step()
        return self.game_master.winner
    
    async def connect(self, websocket: WebSocket):
        await websocket.accept()
        self.active_connections.add(websocket)
        if self.game_master:
            await websocket.send_text(self.game_master.truncated_json())
    
    async def disconnect(self, websocket: WebSocket):
        self.active_connections.remove(websocket)
    
    async def broadcast_state(self):
        if not self.game_master:
            return
            
        if self.is_abandoned():
            self.n_steps_since_last_broadcast += 1
            if self.n_steps_since_last_broadcast >= 3:
                del games[self.game_master.game_id]
                self.is_killed = True
                return
        else:
            self.n_steps_since_last_broadcast = 0
            
        state_json = self.game_master.truncated_json()
        disconnected = set()
        for connection in self.active_connections:
            try:
                await connection.send_text(state_json)
            except:
                disconnected.add(connection)
        self.active_connections -= disconnected
        
    def is_abandoned(self) -> bool:
        return not self.active_connections

games:dict[str, GameStateWebSocket] = {}


def get_game_data(game_id: str):
    ongoing_path = Path("database/ongoing_games") / f"{game_id}.json"
    finished_path = Path("database/finished_games") / f"{game_id}.json"
    
    if ongoing_path.exists():
        return GameMaster.model_validate_json(ongoing_path.read_text())
    elif finished_path.exists():
        return GameMaster.model_validate_json(finished_path.read_text())

@app.get("/get_game/{game_id}")
async def get_game(game_id: str):
    result = get_game_data(game_id)
    if result is None:
        raise HTTPException(status_code=404, detail="Game not found")
    response = JSONResponse(content=result.model_dump())
    response.headers["Access-Control-Allow-Origin"] = "*"
    return response
    
@app.get("/games")
async def get_games():
    ongoing_games = [f.stem for f in Path("database/ongoing_games").glob("*.json")]
    finished_games = [f.stem for f in Path("database/finished_games").glob("*.json")]
    
    response = JSONResponse(content={
        "ongoing_games": ongoing_games,
        "finished_games": finished_games
    })
    response.headers["Access-Control-Allow-Origin"] = "*"
    return response


# --------------------------------------------------------------------------
# cards
#
# The web app used to call api.scryfall.com directly, once per card per render.
# Serving cards out of the local bulk index instead means no rate limit, no
# round trip per card, and one place where a name becomes a card.
# --------------------------------------------------------------------------

@app.post("/api/cards")
async def get_cards(names: list[str] = Body(..., embed=True)):
    """Look up many cards at once, so rendering a board is a single request."""
    found = {}
    missing = []
    for name in names:
        info = game_state.card_db.get(name)
        if info is None:
            missing.append(name)
        else:
            found[name] = info
    return {"cards": found, "missing": missing}


# These use the `:path` converter because split and transform cards are named
# "Fire // Ice" — a plain `{name}` refuses to match the slashes and 404s on a
# perfectly real card. The more specific suffixes must be declared first.
@app.get("/api/cards/{name:path}/image")
async def get_card_image(name: str, size: str = "normal", printing: Optional[str] = None):
    """Serve a card image from the disk cache, fetching it from Scryfall once.

    `printing` selects a specific art by "<set>/<collector number>"; without it
    the card's default printing is used.
    """
    if size not in card_images.SIZES:
        raise HTTPException(status_code=400, detail=f"size must be one of {card_images.SIZES}")

    url = None
    if printing:
        set_code, _, number = printing.partition("/")
        for candidate in game_state.card_db.printings_for(name):
            if candidate["set"] == set_code.lower() and candidate["number"] == number:
                url = candidate["image_small"] if size == "small" else candidate["image"]
                break
    if url is None:
        url = game_state.card_db.image_url(name, size=size)
    if url is None:
        raise HTTPException(status_code=404, detail=f"No image for {name!r}")

    data, media_type = await card_images.fetch_image(url)
    # Card art never changes once printed, so let the browser keep it too.
    return Response(content=data, media_type=media_type, headers={"Cache-Control": "public, max-age=31536000, immutable"})


@app.get("/api/cards/{name:path}/printings")
async def get_card_printings(name: str):
    """Every printing of a card, for the art picker.

    Empty unless `python scryfall.py download --all` has been run — the
    printings dump is large and only the art picker needs it.
    """
    canonical = game_state.card_db.resolve(name)
    if canonical is None:
        raise HTTPException(status_code=404, detail=f"No card named {name!r}")
    return {"name": canonical, "printings": game_state.card_db.printings_for(canonical)}


@app.get("/api/cards")
async def search_cards(q: str, limit: int = 20):
    """Name-prefix search, for deck editor autocomplete."""
    query = scryfall.normalize_name(q)
    if not query:
        return {"results": []}
    starts, contains = [], []
    for name in game_state.card_db.cards:
        normalized = scryfall.normalize_name(name)
        if normalized.startswith(query):
            starts.append(name)
        elif query in normalized:
            contains.append(name)
        if len(starts) >= limit:
            break
    return {"results": (starts + contains)[:limit]}


@app.get("/api/cards/{name:path}")
async def get_card(name: str):
    info = game_state.card_db.get(name)
    if info is None:
        return JSONResponse(
            status_code=404,
            content={"detail": f"No card named {name!r}", "suggestions": game_state.card_db.suggest(name)},
        )
    return info


# --------------------------------------------------------------------------
# decks
# --------------------------------------------------------------------------

@app.get("/api/decks")
async def get_decks():
    return {"decks": decklist.available_decks()}


@app.get("/api/decks/{name}")
async def get_deck(name: str):
    try:
        deck = decklist.load(name)
    except FileNotFoundError:
        raise HTTPException(status_code=404, detail=f"No deck named {name!r}")
    return _deck_response(deck)


@app.post("/api/decks/resolve")
async def resolve_deck(text: str = Body(..., embed=True), name: str = Body("", embed=True)):
    """Resolve a pasted decklist against the card database.

    Unknown names come back as data rather than an error, because the point of
    this endpoint is to tell a player which line they mistyped.
    """
    return _deck_response(decklist.resolve_decklist_text(text, name=name))


def _deck_response(deck: decklist.ResolvedDeck) -> dict:
    return {
        "name": deck.name,
        "mainboard": deck.mainboard,
        "sideboard": deck.sideboard,
        "commanders": deck.commanders,
        "size": deck.size,
        "valid": deck.is_valid,
        "unresolved": [
            {"name": card.name, "count": card.count, "section": card.section, "suggestions": card.suggestions}
            for card in deck.unresolved
        ],
    }


# --------------------------------------------------------------------------
# rules
# --------------------------------------------------------------------------

@app.get("/api/rules/{number}")
async def get_rule(number: str):
    if not comprehensive_rules.is_available():
        raise HTTPException(status_code=503, detail="Rules not downloaded. Run: python comprehensive_rules.py download")
    found = comprehensive_rules.rules().subrules(number)
    if not found:
        raise HTTPException(status_code=404, detail=f"No rule {number}")
    return {"rules": found}


@app.get("/api/rules")
async def search_rules(q: str, limit: int = 10):
    if not comprehensive_rules.is_available():
        raise HTTPException(status_code=503, detail="Rules not downloaded. Run: python comprehensive_rules.py download")
    rules = comprehensive_rules.rules()
    return {"version": rules.version, "results": rules.search(q, limit=limit)}


@app.websocket("/ws/{game_id}")
async def websocket_endpoint(websocket: WebSocket, game_id: str):
    if game_id not in games:
        await websocket.close(code=1000, reason="Game not found")
        return
        
    game = games[game_id]
    await game.connect(websocket)
    try:
        while True:
            await websocket.receive_text()  # Keep connection alive
    except:
        await game.disconnect(websocket)

@app.post("/create_game")
@app.options("/create_game")
async def create_game(request: Request):
    if request.method == "OPTIONS":
        response = JSONResponse(content={})
        response.headers["Access-Control-Allow-Origin"] = "*"
        response.headers["Access-Control-Allow-Methods"] = "*"
        response.headers["Access-Control-Allow-Headers"] = "*"
        return response
        
    # Decks are chosen by name; the client never sends card data.
    try:
        body = await request.json()
    except Exception:
        body = {}
    deck_names = body.get("decks") if isinstance(body, dict) else None

    game_id = str(uuid.uuid4())
    game = GameStateWebSocket(game_id=game_id, deck_names=deck_names)
    games[game_id] = game
    
    # Start the game loop in the background using the global task group
    request.app.state.task_group.start_soon(game.game_loop)
    
    response = JSONResponse(content={"game_id": game_id})
    response.headers["Access-Control-Allow-Origin"] = "*"
    response.headers["Access-Control-Allow-Methods"] = "*" 
    response.headers["Access-Control-Allow-Headers"] = "*"
    return response

@app.get("/playmat/{game_id}/{player_index}.png")
async def get_playmat(game_id: str, player_index: str):
    game = get_game_data(game_id)
    if game is None:
        game = games.get(game_id).game_master
    if game is None:
        raise HTTPException(status_code=404, detail="Game not found")
    deck = game.game_state.player_decklists[int(player_index)]

    image_url_path = await image_generation.generate_playmat_for_deck(deck)
    return RedirectResponse(url=image_url_path, status_code=303)
