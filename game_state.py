from pydantic import BaseModel, Field
from typing import Optional, Literal, Union, TypedDict, List, NotRequired
import random
from enum import Enum, auto
import json
from pathlib import Path
import copy

import scryfall

Card = str  # Type alias

CardOrToken = Card

class Color(str, Enum):
    WHITE = "WHITE"
    BLUE = "BLUE"
    BLACK = "BLACK"
    RED = "RED"
    GREEN = "GREEN"
    
class CardInfo(TypedDict):
    "All gameplay relevant information on a card."
    name: str
    manaCost: str 
    manaValue: int
    
    colors: List[Color]
    types: List[str]
    subtypes: NotRequired[List[str]]
    supertypes: NotRequired[List[str]]
    
    # power and toughness are sometimes strings
    power: NotRequired[Union[int, str, None]]
    toughness: NotRequired[Union[int, str, None]]
    loyalty: NotRequired[Union[int, str, None]]
    
    text: str
    
    isToken: NotRequired[bool]
    
    # for deckbuilding only
    colorIdentity: NotRequired[List[str]]
    number: NotRequired[str]
    legalities:NotRequired[list[str]] # list of lowercase format names

def _load_card_db() -> scryfall.CardDatabase:
    """Every card we know about, from Scryfall when it has been downloaded.

    Falls back to the old MTGJSON export so a checkout without `data/` still
    runs; Scryfall is preferred because it is what the UI renders images from,
    and having the two disagree about a card's name is the one failure mode
    that is invisible until a card silently fails to display.
    """
    if scryfall.is_available():
        return scryfall.database()
    legacy = Path("assets/AtomicCardsGameplay.json")
    if legacy.exists():
        return scryfall.CardDatabase.from_cards(json.load(legacy.open())["data"])
    raise FileNotFoundError(
        "No card database. Run: python scryfall.py download"
    )

card_db: scryfall.CardDatabase = _load_card_db()

# Kept as `{"data": {...}}` because the rest of the program already indexes it
# that way; it is the same dict the CardDatabase resolves against, so cards
# registered through either view are visible to both.
card_database: dict[str, dict[str, CardInfo]] = {"data": card_db.cards}

def get_card_info(name:str) -> CardInfo:
    info = card_db.get(name)
    if info is None:
        suggestions = card_db.suggest(name)
        hint = f" Did you mean: {', '.join(suggestions)}?" if suggestions else ""
        raise KeyError(f"No card named {name!r} in the card database.{hint}")
    return info

def resolve_card_name(name:str) -> Optional[str]:
    "Canonical Scryfall name for a name a player or model typed, or None."
    return card_db.resolve(name)

def card_image_url(name:str, size:str="normal") -> Optional[str]:
    "Scryfall image URL for a card, used by the UI and the replay viewer."
    return card_db.image_url(name, size)

def register_token_card_info(name:str, types:List[str], subtypes:list[str], colors:List[Color], power:Optional[int]=None, toughness:Optional[int]=None, text:str='') -> Card:
    """Token names don't contain 'Token', eg name is 'Goblin' not 'Goblin Token'"""
    assert name not in card_database['data'], f"Card {name} already exists"
    new_card_info: CardInfo = {
        "name": name,
        "manaCost": "",
        "manaValue": 0,
        "colors":colors,
        "types": types,
        "subtypes": subtypes,
        "power": power,
        "toughness": toughness,
        "text": text,
        "isToken": True
    }
    card_db.add(name, new_card_info)
    return name


class TurnStep(str, Enum):
    UNTAP = "UNTAP"
    UPKEEP = "UPKEEP"
    DRAW = "DRAW" 
    MAIN_1 = "MAIN_1"
    BEGIN_COMBAT = "BEGIN_COMBAT"
    DECLARE_ATTACKERS = "DECLARE_ATTACKERS"
    DECLARE_BLOCKERS = "DECLARE_BLOCKERS"
    FIRST_STRIKE_DAMAGE = "FIRST_STRIKE_DAMAGE"
    COMBAT_DAMAGE = "COMBAT_DAMAGE"
    END_COMBAT = "END_COMBAT"
    MAIN_2 = "MAIN_2"
    END = "END"
    CLEANUP = "CLEANUP"


class DeckList(BaseModel):
    "Decklist for a player at the beginning of the game. Mapping from card name to count."
    mainboard: dict[Card, int] # card name to count
    sideboard: dict[Card, int] # card name to count
    
class BattlefieldCard(BaseModel):
    "A card on the battlefield. Has an ID which other cards can reference."
    battlefield_id: int
    card: CardOrToken
    owner: int
    counters: dict[str, int]
    tapped: bool
    effects:list[str]
    attached_to: Optional[int]
    marked_damage: int
    entered_battlefield_this_turn: bool = Field(default=True)
    judge_private_notes: str = Field(default="", description="Notes from the game judge to remember relating to this card that are not shown to players, such as what face down card something is attached to. The judge must keep this up to date manually.")
    judge_public_notes: str = Field(default="", description="Public notes from the game judge relating to this card, such as the color chosen when Emeria enters the battlefield, or cards it is linked to in some way, eg the Soulbond mechanic or Dauntless Bodyguard. The judge must keep this up to date manually.")
    
    
    @classmethod
    def from_card(cls, card: CardOrToken, owner: int, battlefield_id: int) -> "BattlefieldCard":
        assert card in card_db, f"Card {card} not found in card database. Use create_token_card_info to create a new token."
        return cls(
            battlefield_id=battlefield_id,
            card=card,
            owner=owner,
            counters={},
            tapped=False,
            effects=[],
            attached_to=None,
            marked_damage=0,
            entered_battlefield_this_turn=True
        )

def sort_key(card: Card):
    info = get_card_info(card)
    mana_value = info.get("manaValue", 0)
    types = info.get("types", [])
    
    # Priority within each mana value (higher = first)
    type_priority = 4 if 'Basic' in info.get('supertypes', []) else( 3 if "Land" in types else (1 if "Creature" in types else 2))
    
    return (mana_value, -type_priority)

class PlayerBoard(BaseModel):
    "The entire state of a player, including their hand, battlefield, counters and tokens, graveyard, etc."
    library: list[Card]
    hand: list[Card] = Field(default_factory=list, description="Cards in hand. Note that cards are displayed in mana value order but stored unsorted.")
    
    def get_hand_sorted(self) -> list[Card]:
        return sorted(self.hand, key=sort_key)
        
    graveyard: list[Card] = Field(default_factory=list)
    exile: list[Card] = Field(default_factory=list)
    life: int = Field(default=20)
    counters: dict[str, int] = Field(default_factory=dict)
    battlefield: dict[int, BattlefieldCard] = Field(default_factory=dict)
    
    def untap_all(self):
        for battlefield_card in self.battlefield.values():
            battlefield_card.tapped = False
            
    def battlefield_to_graveyard(self, battlefield_ids: list[int]):
        for battlefield_id in battlefield_ids:
            battlefield_card = self.battlefield[battlefield_id]
            self.graveyard.append(battlefield_card.card)
            del self.battlefield[battlefield_id]
    
    def battlefield_to_exile(self, battlefield_ids: list[int]):
        for battlefield_id in battlefield_ids:
            battlefield_card = self.battlefield[battlefield_id]
            self.exile.append(battlefield_card.card)
            del self.battlefield[battlefield_id]
            
    def tap_permanents(self, battlefield_ids: list[int]):
        for battlefield_id in battlefield_ids:
            self.battlefield[battlefield_id].tapped = True
            
    def cleanup_damage(self):
        for battlefield_card in self.battlefield.values():
            battlefield_card.marked_damage = 0
            
    def draw_cards(self, number_of_cards: int=1):
        for _ in range(number_of_cards):
            self.hand.append(self.library.pop())
                    
    def remove_card_from_hand(self, card: Card):
        self.hand.remove(card)
                    
    @classmethod
    def init_from_decklist(cls, decklist: DeckList):
        initial_library = [card for card,count in decklist.mainboard.items() for _ in range(count)]
        random.shuffle(initial_library)
        initial_library, initial_hand = initial_library[7:], initial_library[:7]
        self = cls(library=initial_library, hand=initial_hand)
        return self
        
    @property
    def battlefield_sorted(self) -> list[BattlefieldCard]:
        return sorted(self.battlefield.values(), key=lambda card: sort_key(card.card))
        
class GameState(BaseModel):
    model_config = {"arbitrary_types_allowed":True}
    
    player_decklists: list[DeckList]
    player_boards: list[PlayerBoard]
    stack: list[str] = Field(default_factory=list, description="List of text descriptions of spells and abilities on the stack. Only put spells and abilities here if players need to take actions while they are on the stack.")
    next_battlefield_id: int = Field(default=0)
    active_player_index: int = Field(default=0)
    turn_step: TurnStep = Field(default=TurnStep.UNTAP)
    turn_number: int = Field(default=1, description="The number of the current turn, starting from 1. Each player taking a turn is 1 turn.")
    starting_player_index: int = Field(default=0)
    random_state: int = Field(default_factory=lambda: random.randint(0, 2**32-1), description="Random state used to make the game state deterministic for a given player.")
    
    
    def cleanup_damage(self):
        for player_board in self.player_boards:
            player_board.cleanup_damage()
    
    def shuffle_library(self, player_index: int):
        rstate = random.Random(self.random_state)
        rstate.shuffle(self.player_boards[player_index].library)
        self.random_state = rstate.randint(0, 2**32-1)
            
    def add_card_to_battlefield(self,player_index: int, card: CardOrToken):
        battlefield_card = BattlefieldCard.from_card(card, player_index, self.next_battlefield_id)
        self.player_boards[player_index].battlefield[self.next_battlefield_id] = battlefield_card
        self.next_battlefield_id += 1

    def deal_damage(self, player_index: int, battlefield_ids: list[int], damage: int):
        for battlefield_id in battlefield_ids:
            battlefield_card = self.player_boards[player_index].battlefield[battlefield_id]
            battlefield_card.marked_damage += damage
            if battlefield_card.marked_damage >= battlefield_card.toughness:
                self.player_boards[player_index].battlefield_to_graveyard([battlefield_id])
                    
    @classmethod
    def init_from_decklists(cls, decklists: list[DeckList]):
        self = cls(player_decklists=decklists, player_boards=[PlayerBoard.init_from_decklist(decklist) for decklist in decklists])
        return self
        
    @classmethod
    def init_mirror(cls, decklist: DeckList):
        "init with identical shuffles to reduce variance in initial game state"
        randomized_player_board = PlayerBoard.init_from_decklist(decklist)
        player_boards = [copy.deepcopy(randomized_player_board) for _ in range(2)]
        
        self = cls(player_decklists=[decklist]*2, player_boards=player_boards)
        return self
        
    def reset_entered_battlefield_this_turn(self):
        for player_board in self.player_boards:
            for battlefield_card in player_board.battlefield.values():
                battlefield_card.entered_battlefield_this_turn = False

    def advance_to_step_simple(self, step: TurnStep):
        "Advance to next step assuming no other effects. Handles untap, draw, and cleaning up damage.If there are other effects, use this function multiple times with other code in between to handle them, eg advance to upkeep, run code to handle specific upkeep effects, then advance to draw"
        while True:
            if self.turn_step == step:
                return
            current_step_index = list(TurnStep).index(self.turn_step)
            next_step_index = (current_step_index + 1)
            if next_step_index >= len(TurnStep):
                next_step_index = 0
                self.active_player_index = (self.active_player_index + 1) % len(self.player_boards)
                print(f"advance_to_step_simple set active player to {self.active_player_index}")
                if self.active_player_index == self.starting_player_index:
                    self.turn_number += 1
            self.turn_step = list(TurnStep)[next_step_index]
            if self.turn_step == TurnStep.UNTAP:
                self.reset_entered_battlefield_this_turn()
                self.player_boards[self.active_player_index].untap_all()
            elif self.turn_step == TurnStep.DRAW:
                self.player_boards[self.active_player_index].draw_cards(1)
            elif self.turn_step == TurnStep.CLEANUP:
                self.cleanup_damage()
                if len(self.player_boards[self.active_player_index].hand)>7:
                    print(f"WARNING: Aborted at cleanup step for player {self.active_player_index}. Player has {len(self.player_boards[self.active_player_index].hand)}>7 cards in hand. Please manually handle discarding to hand size if applicable then continue.")
                    return