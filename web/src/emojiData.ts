// Every emoji the picker offers, with its name and, after a bar, other words
// it is found by. Countries' flags are by their codes: the browser names them
// in the reader's own language. Loaded when the picker first opens. Those
// newer than Unicode 15.1 (2023) are left out: many devices still draw them
// as empty boxes.
//
// The characters and their names are those of the Unicode Character Database,
// version 16.0, under the Unicode License v3 (emojiData.LICENSE). The
// groups, the plainer names and the other words were written for this app and
// are under its own licence.

export interface EmojiGroup {
  name: string;
  /// Stands for the group on its button.
  icon: string;
  /// One a line: the emoji, its name, and other words after a bar.
  emoji: string;
}

export const GROUPS: EmojiGroup[] = [
  {
    name: "Faces and hearts",
    icon: "😀",
    emoji: `😀 grinning face
😁 grinning face with smiling eyes
😂 face with tears of joy|laugh lol haha
😃 smiling face with open mouth
😄 smiling face with open mouth and smiling eyes
😅 grinning face with sweat|phew relief nervous
😆 smiling face with open mouth and tightly closed eyes
😇 smiling face with halo|angel innocent
😈 smiling face with horns
😉 winking face
😊 smiling face with smiling eyes
😋 face savouring delicious food
😌 relieved face
😍 smiling face with heart eyes|love
😎 smiling face with sunglasses|cool
😏 smirking face
😐 neutral face|meh
😑 expressionless face
😒 unamused face
😓 downcast face with sweat
😔 pensive face|sad
😕 confused face
😖 confounded face
😗 kissing face
😘 face blowing a kiss|love
😙 kissing face with smiling eyes
😚 kissing face with closed eyes
😛 face with stuck out tongue
😜 face with stuck out tongue and winking eye
😝 face with stuck out tongue and tightly closed eyes
😞 disappointed face|sad
😟 worried face
😠 angry face|mad
😡 pouting face|angry mad rage
😢 crying face|sad tear
😣 persevering face
😤 face with steam from nose|triumph
😥 disappointed but relieved face
😦 frowning face with open mouth
😧 anguished face
😨 fearful face
😩 weary face
😪 sleepy face|tired
😫 tired face
😬 grimacing face|awkward
😭 loudly crying face|sob sad
😮 face with open mouth|wow surprised
😮‍💨 face exhaling|sigh relief
😯 hushed face
😰 face with open mouth and cold sweat
😱 face screaming in fear|scared
😲 astonished face|wow
😳 flushed face|embarrassed
😴 sleeping face|zzz tired
😵 dizzy face
😵‍💫 face with spiral eyes|dizzy
😶 face without mouth|silent
😷 face with medical mask|sick
🙁 slightly frowning face|sad
🙂 slightly smiling face
🙂‍↔️ head shaking horizontally|no
🙂‍↕️ head shaking vertically yes nod
🙃 upside down face
🙄 face with rolling eyes
🤐 zipper mouth face|secret quiet
🤑 money mouth face|rich
🤒 face with thermometer|sick ill
🤓 nerd face
🤔 thinking face|hmm wonder
🤕 face with head bandage
🤖 robot face
🤗 hugging face|hug
🤠 face with cowboy hat
🤡 clown face
🤢 nauseated face|sick
🤣 rolling on the floor laughing|rofl lol haha
🤤 drooling face
🤥 lying face|pinocchio
🤧 sneezing face
🤨 face with raised eyebrow|suspicious
🤩 star struck|wow
🤪 grinning face with one large and one small eye
🤫 shushing face|quiet
🤬 serious face with symbols covering mouth
🤭 smiling face with smiling eyes and hand covering mouth
🤮 vomiting face|sick
🤯 exploding head|mind blown
🥰 smiling face with hearts|love
🥱 yawning face|tired bored
🥲 smiling face with tear|sad
🥳 partying face|party birthday celebrate
🥴 face with uneven eyes and wavy mouth
🥵 overheated face
🥶 freezing face
🥸 disguised face
🥹 face holding back tears
🥺 pleading face please puppy eyes
🧐 face with monocle
🫠 melting face
🫡 saluting face|yes respect
🫢 face with open eyes and hand over mouth|oops
🫣 face with peeking eye
🫤 face with diagonal mouth
🫥 dotted line face
🫦 biting lip
🫧 bubbles
🫨 shaking face
☹️ frowning face|sad
☺️ smiling face
👿 imp
💀 skull|dead
☠️ skull and crossbones
💩 pile of poo|poop
👹 japanese ogre
👺 japanese goblin
👻 ghost
👼 baby angel
👽 extraterrestrial alien
👾 alien monster
😺 smiling cat face with open mouth
😸 grinning cat face with smiling eyes
😹 cat face with tears of joy
😻 smiling cat face with heart shaped eyes
😼 cat face with wry smile
😽 kissing cat face with closed eyes
😾 pouting cat face
😿 crying cat face
🙀 weary cat face
🙈 see no evil monkey
🙉 hear no evil monkey
🙊 speak no evil monkey
❤️ red heart|love
❤️‍🔥 heart on fire|love
❤️‍🩹 mending heart
🧡 orange heart
💛 yellow heart
💚 green heart
💙 blue heart
🩵 light blue heart
💜 purple heart
🩷 pink heart
🤎 brown heart
🖤 black heart
🩶 grey heart
🤍 white heart
💔 broken heart|sad
❣️ heavy heart exclamation mark ornament
💕 two hearts
💖 sparkling heart
💗 growing heart
💘 heart with arrow
💝 heart with ribbon
💓 beating heart
💞 revolving hearts
💟 heart decoration
💌 love letter
💋 kiss mark
💯 hundred points|100 perfect
💢 anger symbol
💥 collision symbol
💫 dizzy symbol
💦 sweat droplets
💨 dashing away|wind fast
🕳️ hole
💬 speech balloon
🗨️ left speech bubble
🗯️ right anger bubble
💭 thought balloon
💤 sleeping symbol`,
  },
  {
    name: "People",
    icon: "👋",
    emoji: `👋 waving hand|hello hi bye
🤚 raised back of hand
🖐️ raised hand with fingers splayed
✋ raised hand|stop high five
🖖 raised hand with part between middle and ring fingers
🫱 rightwards hand
🫲 leftwards hand
🫳 palm down hand
🫴 palm up hand
🫷 leftwards pushing hand
🫸 rightwards pushing hand
👌 ok hand|perfect
🤌 pinched fingers
🤏 pinching hand
✌️ victory hand|peace
🤞 crossed fingers|luck hope
🫰 hand with index finger and thumb crossed
🤟 love you gesture
🤘 sign of the horns|rock metal
🤙 call me hand|shaka
👈 hand pointing left
👉 hand pointing right
👆 hand pointing up|this
🖕 middle finger
👇 hand pointing down
☝️ index finger pointing up|one
🫵 index pointing at the viewer
👍 thumbs up|yes like ok agree +1
👎 thumbs down|no dislike -1
✊ raised fist
👊 oncoming fist bump|punch
🤛 left facing fist
🤜 right facing fist
👏 clapping hands|applause bravo well done
🙌 raising hands|hooray praise celebrate
🫶 heart hands|love
👐 open hands sign
🤲 palms up together
🤝 handshake|deal agree
🙏 folded hands|please thanks thank you pray hope
✍️ writing hand
💅 nail polish
🤳 selfie
💪 flexed biceps|strong muscle
🦾 mechanical arm
🦿 mechanical leg
🦵 leg
🦶 foot
👂 ear
🦻 ear with hearing aid
👃 nose
🧠 brain
🫀 anatomical heart
🫁 lungs
🦷 tooth
🦴 bone
👀 eyes|look see
👁️ eye
👁️‍🗨️ eye in speech bubble
👅 tongue
👄 mouth
🫦 biting lip
👶 baby
🧒 child
🧓 older adult
🧑 adult
🧑‍⚕️ person health worker|doctor nurse
🧑‍⚖️ person judge
🧑‍✈️ person pilot
🧑‍🌾 person farmer
🧑‍🍳 person cook|chef
🧑‍🍼 person feeding baby
🧑‍🎄 mx claus|christmas
🧑‍🎓 person student|graduate
🧑‍🎤 person singer
🧑‍🎨 person artist|painter
🧑‍🏫 person teacher
🧑‍🏭 person factory worker
🧑‍💻 person technologist|programmer developer
🧑‍💼 person office worker
🧑‍🔧 person mechanic|plumber
🧑‍🔬 person scientist
🧑‍🚀 person astronaut
🧑‍🚒 person firefighter
🧑‍🦯 person with white cane|blind
🧑‍🦼 person in motorised wheelchair
🧑‍🦽 person in manual wheelchair
🧑‍🦰 person with red hair
🧑‍🦱 person with curly hair
🧑‍🦲 person bald
🧑‍🦳 person with white hair
🧑‍🤝‍🧑 people holding hands
👦 boy
👧 girl
👨 man
👨‍⚕️ man health worker|doctor nurse
👨‍⚖️ man judge
👨‍✈️ man pilot
👨‍🌾 man farmer
👨‍🍳 man cook|chef
👨‍🍼 man feeding baby
👨‍🎓 man student|graduate
👨‍🎤 man singer
👨‍🎨 man artist|painter
👨‍🏫 man teacher
👨‍🏭 man factory worker
👨‍💻 man technologist|programmer developer
👨‍💼 man office worker
👨‍🔧 man mechanic|plumber
👨‍🔬 man scientist
👨‍🚀 man astronaut
👨‍🚒 man firefighter
👨‍🦯 man with white cane|blind
👨‍🦼 man in motorised wheelchair
👨‍🦽 man in manual wheelchair
👨‍🦰 man with red hair
👨‍🦱 man with curly hair
👨‍🦲 man bald
👨‍🦳 man with white hair
👨‍👧 family man girl
👨‍👦 family man boy
👨‍❤️‍👨 couple with heart man man|love
👨‍❤️‍💋‍👨 kiss man man|love
👩 woman
👩‍⚕️ woman health worker|doctor nurse
👩‍⚖️ woman judge
👩‍✈️ woman pilot
👩‍🌾 woman farmer
👩‍🍳 woman cook|chef
👩‍🍼 woman feeding baby
👩‍🎓 woman student|graduate
👩‍🎤 woman singer
👩‍🎨 woman artist|painter
👩‍🏫 woman teacher
👩‍🏭 woman factory worker
👩‍💻 woman technologist|programmer developer
👩‍💼 woman office worker
👩‍🔧 woman mechanic|plumber
👩‍🔬 woman scientist
👩‍🚀 woman astronaut
👩‍🚒 woman firefighter
👩‍🦯 woman with white cane|blind
👩‍🦼 woman in motorised wheelchair
👩‍🦽 woman in manual wheelchair
👩‍🦰 woman with red hair
👩‍🦱 woman with curly hair
👩‍🦲 woman bald
👩‍🦳 woman with white hair
👩‍👧 family woman girl
👩‍👦 family woman boy
👩‍❤️‍👨 couple with heart woman man|love
👩‍❤️‍👩 couple with heart woman woman|love
👩‍❤️‍💋‍👨 kiss woman man|love
👩‍❤️‍💋‍👩 kiss woman woman|love
🧔 bearded person
🧔‍♀️ woman bearded person
🧔‍♂️ man bearded person
👱 person with blond hair
👱‍♀️ woman with blond hair
👱‍♂️ man with blond hair
👴 older man
👵 older woman
🙍 person frowning
🙍‍♀️ woman frowning
🙍‍♂️ man frowning
🙎 person with pouting face
🙎‍♀️ woman with pouting face
🙎‍♂️ man with pouting face
🙅 person gesturing no
🙅‍♀️ woman gesturing no
🙅‍♂️ man gesturing no
🙆 person gesturing ok
🙆‍♀️ woman gesturing ok
🙆‍♂️ man gesturing ok
💁 person tipping hand|information
💁‍♀️ woman tipping hand|information
💁‍♂️ man tipping hand|information
🙋 person raising hand
🙋‍♀️ woman raising hand
🙋‍♂️ man raising hand
🧏 deaf person
🧏‍♀️ woman deaf person
🧏‍♂️ man deaf person
🙇 person bowing|sorry
🙇‍♀️ woman bowing|sorry
🙇‍♂️ man bowing|sorry
🤦 facepalm
🤦‍♀️ woman facepalm
🤦‍♂️ man facepalm
🤷 shrug|dunno
🤷‍♀️ woman shrug|dunno
🤷‍♂️ man shrug|dunno
👮 police officer
👮‍♀️ woman police officer
👮‍♂️ man police officer
🕵️ sleuth or spy
🕵️‍♀️ woman sleuth or spy
🕵️‍♂️ man sleuth or spy
💂 guard
💂‍♀️ woman guard
💂‍♂️ man guard
🥷 ninja
👷 construction worker
👷‍♀️ woman construction worker
👷‍♂️ man construction worker
🫅 person with crown
🤴 prince
👸 princess
👳 person wearing turban
👳‍♀️ woman wearing turban
👳‍♂️ man wearing turban
👲 man with gua pi mao
🧕 person with headscarf
🤵 person in tuxedo|groom wedding
🤵‍♀️ woman in tuxedo|groom wedding
🤵‍♂️ man in tuxedo|groom wedding
👰 person with veil|bride wedding
👰‍♀️ woman with veil|bride wedding
👰‍♂️ man with veil|bride wedding
🤰 pregnant woman
🫃 pregnant man
🫄 pregnant person
🤱 breast feeding
👼 baby angel
🎅 father christmas|santa
🤶 mother christmas
🦸 superhero
🦸‍♀️ woman superhero
🦸‍♂️ man superhero
🦹 supervillain
🦹‍♀️ woman supervillain
🦹‍♂️ man supervillain
🧙 mage
🧙‍♀️ woman mage
🧙‍♂️ man mage
🧚 fairy
🧚‍♀️ woman fairy
🧚‍♂️ man fairy
🧛 vampire
🧛‍♀️ woman vampire
🧛‍♂️ man vampire
🧜 merperson
🧜‍♀️ woman merperson
🧜‍♂️ man merperson
🧝 elf
🧝‍♀️ woman elf
🧝‍♂️ man elf
🧞 genie
🧞‍♀️ woman genie
🧞‍♂️ man genie
🧟 zombie
🧟‍♀️ woman zombie
🧟‍♂️ man zombie
🧌 troll
💆 face massage
💆‍♀️ woman face massage
💆‍♂️ man face massage
💇 haircut
💇‍♀️ woman haircut
💇‍♂️ man haircut
🚶 pedestrian
🚶‍♀️ woman pedestrian
🚶‍♂️ man pedestrian
🧍 standing person
🧍‍♀️ woman standing person
🧍‍♂️ man standing person
🧎 kneeling person
🧎‍♀️ woman kneeling person
🧎‍♂️ man kneeling person
🏃 runner
🏃‍♀️ woman runner
🏃‍♂️ man runner
💃 dancer
🕺 man dancing
🕴️ man in business suit levitating
👯 people with bunny ears
👯‍♀️ woman with bunny ears
👯‍♂️ man with bunny ears
🧖 person in steamy room
🧖‍♀️ woman in steamy room
🧖‍♂️ man in steamy room
🧗 person climbing
🧗‍♀️ woman climbing
🧗‍♂️ man climbing
🤺 fencer
🏇 horse racing
⛷️ skier
🏂 snowboarder
🏌️ golfer
🏌️‍♀️ woman golfer
🏌️‍♂️ man golfer
🏄 surfer
🏄‍♀️ woman surfer
🏄‍♂️ man surfer
🚣 rowboat
🚣‍♀️ woman rowboat
🚣‍♂️ man rowboat
🏊 swimmer
🏊‍♀️ woman swimmer
🏊‍♂️ man swimmer
⛹️ person with ball
⛹️‍♀️ woman with ball
⛹️‍♂️ man with ball
🏋️ weight lifter
🏋️‍♀️ woman weight lifter
🏋️‍♂️ man weight lifter
🚴 bicyclist
🚴‍♀️ woman bicyclist
🚴‍♂️ man bicyclist
🚵 mountain bicyclist
🚵‍♀️ woman mountain bicyclist
🚵‍♂️ man mountain bicyclist
🤸 person doing cartwheel
🤸‍♀️ woman doing cartwheel
🤸‍♂️ man doing cartwheel
🤼 wrestlers
🤼‍♀️ woman wrestlers
🤼‍♂️ man wrestlers
🤽 water polo
🤽‍♀️ woman water polo
🤽‍♂️ man water polo
🤾 handball
🤾‍♀️ woman handball
🤾‍♂️ man handball
🤹 juggling
🤹‍♀️ woman juggling
🤹‍♂️ man juggling
🧘 person in lotus position
🧘‍♀️ woman in lotus position
🧘‍♂️ man in lotus position
🛀 bath
🛌 sleeping accommodation
👭 women holding hands
👫 woman and man holding hands
👬 men holding hands
💏 kiss
💑 couple with heart
👪 family
🗣️ speaking head
👤 bust in silhouette
👥 busts in silhouette
🫂 people hugging|hug
👣 footprints`,
  },
  {
    name: "Animals and nature",
    icon: "🐻",
    emoji: `🐵 monkey face
🐒 monkey
🦍 gorilla
🦧 orangutan
🐶 dog face
🐕 dog
🐕‍🦺 service dog
🦮 guide dog
🐩 poodle
🐺 wolf face
🦊 fox face
🦝 raccoon
🐱 cat face
🐈 cat
🐈‍⬛ black cat
🦁 lion face
🐯 tiger face
🐅 tiger
🐆 leopard
🐴 horse face
🫎 moose
🫏 donkey
🐎 horse
🦄 unicorn face
🦓 zebra face
🦌 deer
🦬 bison
🐮 cow face
🐂 ox
🐃 water buffalo
🐄 cow
🐷 pig face
🐖 pig
🐗 boar
🐽 pig nose
🐏 ram
🐑 sheep
🐐 goat
🐪 dromedary camel
🐫 bactrian camel
🦙 llama
🦒 giraffe face
🐘 elephant
🦣 mammoth
🦏 rhinoceros
🦛 hippopotamus
🐭 mouse face
🐁 mouse
🐀 rat
🐹 hamster face
🐰 rabbit face
🐇 rabbit
🐿️ chipmunk
🦫 beaver
🦔 hedgehog
🦇 bat
🐻 bear face
🐻‍❄️ polar bear
🐨 koala
🐼 panda face
🦥 sloth
🦦 otter
🦨 skunk
🦘 kangaroo
🦡 badger
🐾 paw prints
🦃 turkey
🐔 chicken
🐓 rooster
🐣 hatching chick
🐤 baby chick
🐥 front facing baby chick
🐦 bird
🐦‍⬛ black bird
🐦‍🔥 phoenix
🐧 penguin
🕊️ dove|peace
🦅 eagle
🦆 duck
🦢 swan
🦉 owl
🦤 dodo
🪶 feather
🦩 flamingo
🦚 peacock
🦜 parrot
🪽 wing
🪿 goose
🐸 frog face
🐊 crocodile
🐢 turtle
🦎 lizard
🐍 snake
🐲 dragon face
🐉 dragon
🦕 sauropod
🦖 t rex
🐳 spouting whale
🐋 whale
🐬 dolphin
🦭 seal
🐟 fish
🐠 tropical fish
🐡 blowfish
🦈 shark
🐙 octopus
🐚 spiral shell
🪸 coral
🪼 jellyfish
🐌 snail
🦋 butterfly
🐛 bug|insect
🐜 ant
🐝 honeybee
🪲 beetle
🐞 lady beetle
🦗 cricket
🪳 cockroach
🕷️ spider
🕸️ spider web
🦂 scorpion
🦟 mosquito
🪰 fly
🪱 worm
🦠 microbe
💐 bouquet
🌸 cherry blossom
💮 flower
🪷 lotus
🏵️ rosette
🌹 rose
🥀 wilted flower
🌺 hibiscus
🌻 sunflower
🌼 blossom
🌷 tulip
🪻 hyacinth
🌱 seedling
🪴 potted plant
🌲 evergreen tree
🌳 deciduous tree
🌴 palm tree
🌵 cactus
🌾 ear of rice
🌿 herb
☘️ shamrock
🍀 four leaf clover
🍁 maple leaf
🍂 fallen leaf
🍃 leaf fluttering in wind
🪹 empty nest
🪺 nest with eggs
🍄 mushroom
🍄‍🟫 brown mushroom
🌑 new moon symbol
🌒 waxing crescent moon symbol
🌓 first quarter moon symbol
🌔 waxing gibbous moon symbol
🌕 full moon symbol
🌖 waning gibbous moon symbol
🌗 last quarter moon symbol
🌘 waning crescent moon symbol
🌙 crescent moon|night
🌚 new moon with face
🌛 first quarter moon with face
🌜 last quarter moon with face
🌝 full moon with face
🌞 sun with face
☀️ sun|sunny
🪐 ringed planet
⭐ star|favourite favorite
🌟 glowing star
🌠 shooting star
🌌 milky way
☁️ cloud
⛅ sun behind cloud
⛈️ thunder cloud and rain
🌤️ sun with small cloud
🌥️ sun behind cloud
🌦️ sun behind cloud with rain
🌧️ cloud with rain
🌨️ cloud with snow
🌩️ cloud with lightning
🌪️ cloud with tornado
🌫️ fog
🌬️ wind blowing face
🌀 cyclone
🌈 rainbow|pride
🌂 closed umbrella
☂️ umbrella
☔ umbrella with rain drops
⛱️ umbrella on ground
⚡ high voltage sign
❄️ snowflake|cold winter
☃️ snowman
⛄ snowman without snow
☄️ comet
🔥 fire|hot lit flame
✨ sparkles|shiny new magic
💧 droplet
🌊 water wave`,
  },
  {
    name: "Food and drink",
    icon: "🍔",
    emoji: `🍇 grapes
🍈 melon
🍉 watermelon
🍊 tangerine
🍋 lemon
🍋‍🟩 lime
🍌 banana
🍍 pineapple
🍎 red apple
🍏 green apple
🍐 pear
🍑 peach
🍒 cherries
🍓 strawberry
🫐 blueberries
🥝 kiwifruit
🍅 tomato
🫒 olive
🥥 coconut
🥑 avocado
🍆 aubergine
🥔 potato
🥕 carrot
🌽 ear of maize
🌶️ hot pepper
🫑 bell pepper
🥒 cucumber
🥬 leafy green
🥦 broccoli
🧄 garlic
🧅 onion
🥜 peanuts
🫘 beans
🌰 chestnut
🫚 ginger root
🫛 pea pod
🍞 bread
🥐 croissant
🥖 baguette bread
🫓 flatbread
🥨 pretzel
🥯 bagel
🥞 pancakes
🧇 waffle
🧀 cheese wedge
🍖 meat on bone
🍗 poultry leg
🥩 cut of meat
🥓 bacon
🍔 hamburger
🍟 french fries
🍕 pizza slice
🌭 hot dog
🥪 sandwich
🌮 taco
🌯 burrito
🫔 tamale
🥙 stuffed flatbread
🧆 falafel
🥚 egg
🍳 cooking
🥘 shallow pan of food
🍲 pot of food
🫕 fondue
🥣 bowl with spoon
🥗 green salad
🍿 popcorn
🧈 butter
🧂 salt shaker
🥫 canned food
🍱 bento box
🍘 rice cracker
🍙 rice ball
🍚 cooked rice
🍛 curry and rice
🍜 steaming bowl
🍝 spaghetti
🍠 roasted sweet potato
🍢 oden
🍣 sushi
🍤 fried shrimp
🍥 fish cake with swirl design
🥮 moon cake
🍡 dango
🥟 dumpling
🥠 fortune cookie
🥡 takeout box
🦀 crab
🦞 lobster
🦐 shrimp
🦑 squid
🦪 oyster
🍦 soft ice cream
🍧 shaved ice
🍨 ice cream
🍩 doughnut
🍪 cookie|biscuit
🎂 birthday cake
🍰 shortcake
🧁 cupcake
🥧 pie
🍫 chocolate bar
🍬 candy
🍭 lollipop
🍮 custard
🍯 honey pot
🍼 baby bottle
🥛 glass of milk
☕ hot beverage|coffee tea
🫖 teapot
🍵 teacup without handle
🍶 sake bottle and cup
🍾 bottle with popping cork
🍷 wine glass
🍸 cocktail glass
🍹 tropical drink
🍺 beer mug|drink
🍻 clinking beer mugs|cheers
🥂 clinking glasses|cheers toast
🥃 tumbler glass
🫗 pouring liquid
🥤 cup with straw
🧋 bubble tea
🧃 beverage box
🧉 mate|tea drink
🧊 ice cube
🥢 chopsticks
🍽️ fork and knife with plate
🍴 fork and knife
🥄 spoon
🔪 hocho
🫙 jar
🏺 amphora`,
  },
  {
    name: "Activities",
    icon: "⚽",
    emoji: `🎃 jack o lantern
🎄 christmas tree
🎆 fireworks
🎇 firework sparkler
🧨 firecracker
🎈 balloon
🎉 party popper|tada hooray congratulations celebrate
🎊 confetti ball
🎋 tanabata tree
🎍 pine decoration
🎎 japanese dolls
🎏 carp streamer
🎐 wind chime
🎑 moon viewing ceremony
🧧 red gift envelope
🎀 ribbon
🎁 wrapped gift|present
🎗️ reminder ribbon
🎟️ admission tickets
🎫 ticket
🎖️ military medal
🏆 trophy|win prize
🏅 sports medal
🥇 gold medal|first winner
🥈 second place medal
🥉 third place medal
⚽ football soccer ball
⚾ baseball
🥎 softball
🏀 basketball
🏐 volleyball
🏈 american football
🏉 rugby football
🎾 tennis racquet and ball
🥏 flying disc
🎳 bowling
🏏 cricket bat and ball
🏑 field hockey stick and ball
🏒 ice hockey stick and puck
🥍 lacrosse stick and ball
🏓 table tennis paddle and ball
🏸 badminton racquet and shuttlecock
🥊 boxing glove
🥋 martial arts uniform
🥅 goal net
⛳ flag in hole
⛸️ ice skate
🎣 fishing pole and fish
🤿 diving mask
🎽 running shirt with sash
🎿 ski and ski boot
🛷 sled
🥌 curling stone
🎯 direct hit
🪀 yo yo
🪁 kite
🔫 water pistol|gun
🎱 billiards
🔮 crystal ball
🪄 magic wand
🎮 video game
🕹️ joystick
🎰 slot machine
🎲 game die
🧩 jigsaw puzzle piece
🧸 teddy bear
🪅 pinata
🪩 mirror ball
🪆 nesting dolls
♠️ spade suit
♥️ black heart suit
♦️ diamond suit
♣️ club suit
♟️ chess pawn
🃏 playing card black joker
🀄 mahjong tile red dragon
🎴 flower playing cards
🎭 performing arts
🖼️ frame with picture
🎨 artist palette
🧵 spool of thread
🪡 sewing needle
🧶 ball of yarn
🪢 knot`,
  },
  {
    name: "Travel and places",
    icon: "✈️",
    emoji: `🌍 earth globe europe africa
🌎 earth globe americas
🌏 earth globe asia australia
🌐 globe with meridians
🗺️ world map
🗾 silhouette of japan
🧭 compass
🏔️ snow capped mountain
⛰️ mountain
🌋 volcano
🗻 mount fuji
🏕️ camping
🏖️ beach with umbrella
🏗️ building construction
🏘️ house buildings
🏙️ cityscape
🏚️ derelict house building
🏛️ classical building
🏜️ desert
🏝️ desert island
🏞️ national park
🏟️ stadium
🧱 brick
🪨 rock
🪵 wood
🛖 hut
🏠 house building
🏡 house with garden
🏢 office building
🏣 japanese post office
🏤 european post office
🏥 hospital
🏦 bank
🏨 hotel
🏩 love hotel
🏪 convenience store
🏫 school
🏬 department store
🏭 factory
🏯 japanese castle
🏰 european castle
💒 wedding
🗼 tokyo tower
🗽 statue of liberty
⛪ church
🕌 mosque
🛕 hindu temple
🕍 synagogue
⛩️ shinto shrine
🕋 kaaba
⛲ fountain
⛺ tent
🌁 foggy
🌃 night with stars
🌄 sunrise over mountains
🌅 sunrise
🌆 cityscape at dusk
🌇 sunset over buildings
🌉 bridge at night
♨️ hot springs
🎠 carousel horse
🛝 playground slide
🎡 ferris wheel
🎢 roller coaster
💈 barber pole
🎪 circus tent
🚂 steam locomotive
🚃 railway car
🚄 high speed train
🚅 high speed train with bullet nose
🚆 train
🚇 metro
🚈 light rail
🚉 station
🚊 tram
🚝 monorail
🚞 mountain railway
🚋 tram car
🚌 bus
🚍 oncoming bus
🚎 trolleybus
🚐 minibus
🚑 ambulance
🚒 fire engine
🚓 police car
🚔 oncoming police car
🚕 taxi
🚖 oncoming taxi
🚗 car
🚘 oncoming automobile
🚙 recreational vehicle
🛻 pickup truck
🚚 delivery truck
🚛 articulated lorry
🚜 tractor
🏎️ racing car
🏍️ racing motorcycle
🛵 motor scooter
🦽 manual wheelchair
🦼 motorized wheelchair
🛺 auto rickshaw
🚲 bicycle
🛴 scooter
🛹 skateboard
🛼 roller skate
🚏 bus stop
🛣️ motorway
🛤️ railway track
🛢️ oil drum
⛽ fuel pump
🛞 wheel
🚨 police car light|alert alarm emergency
🚥 horizontal traffic light
🚦 vertical traffic light
🛑 octagonal sign
🚧 construction sign
⚓ anchor
🛟 ring buoy
⛵ sailboat
🛶 canoe
🚤 speedboat
🛳️ passenger ship
⛴️ ferry
🛥️ motor boat
🚢 ship
✈️ airplane
🛩️ small airplane
🛫 airplane departure
🛬 airplane arriving
🪂 parachute
💺 seat
🚁 helicopter
🚟 suspension railway
🚠 mountain cableway
🚡 aerial tramway
🛰️ satellite
🚀 rocket|launch ship fast
🛸 flying saucer
🛎️ bellhop bell
🧳 luggage
⌛ hourglass
⏳ hourglass with flowing sand
⌚ watch
⏰ alarm clock|time
⏱️ stopwatch
⏲️ timer clock
🕰️ mantelpiece clock
🕐 clock face one oclock
🕑 clock face two oclock
🕒 clock face three oclock
🕓 clock face four oclock
🕔 clock face five oclock
🕕 clock face six oclock
🕖 clock face seven oclock
🕗 clock face eight oclock
🕘 clock face nine oclock
🕙 clock face ten oclock
🕚 clock face eleven oclock
🕛 clock face twelve oclock
🕜 clock face one thirty
🕝 clock face two thirty
🕞 clock face three thirty
🕟 clock face four thirty
🕠 clock face five thirty
🕡 clock face six thirty
🕢 clock face seven thirty
🕣 clock face eight thirty
🕤 clock face nine thirty
🕥 clock face ten thirty
🕦 clock face eleven thirty
🕧 clock face twelve thirty`,
  },
  {
    name: "Objects",
    icon: "💡",
    emoji: `👓 eyeglasses
🕶️ dark sunglasses
🥽 goggles
🥼 lab coat
🦺 safety vest
👔 necktie
👕 t shirt
👖 jeans
🧣 scarf
🧤 gloves
🧥 coat
🧦 socks
👗 dress
👘 kimono
🥻 sari
🩱 one piece swimsuit
🩲 briefs
🩳 shorts
🩰 ballet shoes
👙 bikini
👚 womans clothes
👛 purse
👜 handbag
👝 pouch
🛍️ shopping bags
🎒 school satchel
🩴 thong sandal
👞 mans shoe
👟 athletic shoe
🥾 hiking boot
🥿 flat shoe
👠 high heeled shoe
👡 womans sandal
👢 womans boots
🪭 folding hand fan
🪮 hair pick
👑 crown
👒 womans hat
🎩 top hat
🎓 graduation cap
🧢 billed cap
🪖 military helmet
⛑️ helmet with white cross
📿 prayer beads
💄 lipstick
💍 ring
💎 gem stone
🔇 speaker with cancellation stroke
🔈 speaker
🔉 speaker with one sound wave
🔊 speaker with three sound waves
📢 public address loudspeaker
📣 cheering megaphone
📯 postal horn
🔔 bell
🔕 bell with cancellation stroke
🎼 musical score
🎵 musical note
🎶 multiple musical notes
🎙️ studio microphone
🎚️ level slider
🎛️ control knobs
🎤 microphone
🎧 headphone
📻 radio
🎷 saxophone
🪗 accordion
🎸 guitar
🎹 musical keyboard
🎺 trumpet
🎻 violin
🪕 banjo
🥁 drum with drumsticks
🪘 long drum
🪇 maracas
🪈 flute
📱 mobile phone
📲 mobile phone with rightwards arrow at left
☎️ telephone
📞 telephone receiver
📟 pager
📠 fax machine
🔋 battery
🪫 low battery
🔌 electric plug
💻 personal computer
🖥️ desktop computer
🖨️ printer
⌨️ keyboard
🖱️ three button mouse
🖲️ trackball
💽 minidisc
💾 floppy disk
💿 optical disc
📀 dvd
🧮 abacus
🎥 movie camera
🎞️ film frames
📽️ film projector
🎬 clapper board
📺 television
📷 camera|photo
📸 camera with flash
📹 video camera
📼 videocassette
🔍 left pointing magnifying glass
🔎 right pointing magnifying glass
🕯️ candle
💡 light bulb|idea
🔦 electric torch
🏮 izakaya lantern
🪔 diya lamp
📔 notebook with decorative cover
📕 closed book
📖 open book
📗 green book
📘 blue book
📙 orange book
📚 books
📓 notebook
📒 ledger
📃 page with curl
📜 scroll
📄 page facing up
📰 newspaper
🗞️ rolled up newspaper
📑 bookmark tabs
🔖 bookmark
🏷️ label
💰 money bag
🪙 coin
💴 banknote with yen sign
💵 banknote with dollar sign
💶 banknote with euro sign
💷 banknote with pound sign
💸 money with wings|spend
💳 credit card
🧾 receipt
💹 chart with upwards trend and yen sign
✉️ envelope
📧 e mail symbol
📨 incoming envelope
📩 envelope with downwards arrow above
📤 outbox tray
📥 inbox tray
📦 package
📫 closed mailbox with raised flag
📪 closed mailbox with lowered flag
📬 open mailbox with raised flag
📭 open mailbox with lowered flag
📮 postbox
🗳️ ballot box with ballot
✏️ pencil
✒️ black nib
🖋️ lower left fountain pen
🖊️ lower left ballpoint pen
🖌️ lower left paintbrush
🖍️ lower left crayon
📝 memo|note write
💼 briefcase
📁 file folder
📂 open file folder
🗂️ card index dividers
📅 calendar|date
📆 tear off calendar
🗒️ spiral note pad
🗓️ spiral calendar pad
📇 card index
📈 chart with upwards trend
📉 chart with downwards trend
📊 bar chart
📋 clipboard
📌 pushpin|pin
📍 round pushpin
📎 paperclip|attach
🖇️ linked paperclips
📏 straight ruler
📐 triangular ruler
✂️ scissors
🗃️ card file box
🗄️ file cabinet
🗑️ wastebasket
🔏 lock with ink pen
🔐 closed lock with key
🔑 key
🔒 locked|lock private
🔓 unlocked|lock
🗝️ old key
🔨 hammer
🪓 axe
⛏️ pick
⚒️ hammer and pick
🛠️ hammer and wrench
🗡️ dagger knife
⚔️ crossed swords
💣 bomb
🪃 boomerang
🏹 bow and arrow
🛡️ shield
🪚 carpentry saw
🔧 wrench
🪛 screwdriver
🔩 nut and bolt
⚙️ gear
🗜️ compression
⚖️ scales
🦯 probing cane
🔗 link|url
⛓️ chains
⛓️‍💥 broken chain
🪝 hook
🧰 toolbox
🧲 magnet
🪜 ladder
⚗️ alembic
🧪 test tube
🧫 petri dish
🧬 dna double helix
🔬 microscope
🔭 telescope
📡 satellite antenna
💉 syringe
🩸 drop of blood
💊 pill
🩹 adhesive bandage
🩼 crutch
🩺 stethoscope
🩻 x ray
🚪 door
🛗 elevator
🪞 mirror
🪟 window
🛏️ bed
🛋️ couch and lamp
🪑 chair
🚽 toilet
🪠 plunger
🚿 shower
🛁 bathtub
🪤 mouse trap
🪒 razor
🧴 lotion bottle
🧷 safety pin
🧹 broom
🧺 basket
🧻 roll of paper
🪣 bucket
🧼 bar of soap
🫧 bubbles
🪥 toothbrush
🧽 sponge
🧯 fire extinguisher
🛒 shopping trolley|cart
🚬 smoking symbol
⚰️ coffin
🪦 headstone
⚱️ funeral urn
🧿 nazar amulet
🪬 hamsa
🗿 moyai
🪧 placard
🪪 identification card
🎏 carp streamer
🎎 japanese dolls
🎐 wind chime
🧱 brick
🌡️ thermometer
🏳️ white flag|surrender
🏳️‍🌈 rainbow flag|pride
🏳️‍⚧️ transgender flag
🏴 black flag
🏴‍☠️ pirate flag`,
  },
  {
    name: "Symbols",
    icon: "✅",
    emoji: `✅ check mark button|yes done ok tick
❌ cross no wrong
❗ exclamation mark|important
❓ question mark
⚠️ warning|caution
🚫 prohibited|no not allowed
➕ plus|add
➖ minus
➡️ right arrow
⬅️ left arrow
⬆️ up arrow
⬇️ down arrow
©️ copyright sign
®️ registered sign
‼️ double exclamation mark
⁉️ exclamation question mark|interrobang
™️ trade mark sign
ℹ️ information
↔️ left right arrow
↕️ up down arrow
↖️ up left arrow
↗️ up right arrow
↘️ down right arrow
↙️ down left arrow
↩️ left arrow curving return|back
↪️ right arrow curving
⏏️ eject symbol
⏩ fast forward button
⏪ fast reverse button|rewind
⏫ fast up button
⏬ fast down button
⏭️ next track button|skip
⏮️ last track button
⏯️ play or pause button
⏸️ pause button
⏹️ stop button
⏺️ record button
Ⓜ️ circled m
▪️ black small square
▫️ white small square
▶️ play button
◀️ reverse button
◻️ white medium square
◼️ black medium square
◽ white medium small square
◾ black medium small square
☑️ ballot box with check
☢️ radioactive sign
☣️ biohazard sign
☦️ orthodox cross
☪️ star and crescent
☮️ peace symbol
☯️ yin yang
☸️ wheel of dharma
♀️ female sign
♂️ male sign
♈ aries
♉ taurus
♊ gemini
♋ cancer
♌ leo
♍ virgo
♎ libra
♏ scorpius
♐ sagittarius
♑ capricorn
♒ aquarius
♓ pisces
♻️ recycling
♾️ infinity
♿ wheelchair symbol|accessible
⚕️ medical symbol
⚛️ atom symbol
⚜️ fleur de lis
⚧️ transgender symbol
⚪ medium white circle
⚫ medium black circle
⛎ ophiuchus
⛔ no entry
✔️ check mark|tick
✖️ multiply|cross
✝️ latin cross
✡️ star of david
✳️ eight spoked asterisk
✴️ eight pointed black star
❇️ sparkle
❎ cross mark
❔ question mark ornament
❕ exclamation mark ornament
➗ division sign
➰ curly loop
➿ double curly loop
⤴️ right arrow curving up
⤵️ right arrow curving down
⬛ black large square
⬜ white large square
⭕ heavy large circle
〰️ wavy dash
〽️ part alternation mark
㊗️ japanese congratulations button
㊙️ japanese secret button
🅰️ a button
🅱️ b button
🅾️ o button
🅿️ p button|parking
🆎 ab button
🆑 cl
🆒 cool
🆓 free
🆔 id
🆕 new
🆖 ng
🆗 ok
🆘 sos
🆙 up with exclamation mark
🆚 vs
🈁 japanese here button
🈂️ japanese service charge button
🈚 japanese free of charge button
🈯 japanese reserved button
🈲 japanese prohibited button
🈳 japanese vacancy button
🈴 japanese passing grade button
🈵 japanese no vacancy button
🈶 japanese not free of charge button
🈷️ japanese monthly amount button
🈸 japanese application button
🈹 japanese discount button
🈺 japanese open for business button
🉐 japanese bargain button
🉑 japanese acceptable button
🎦 cinema
🏧 automated teller machine
💠 diamond shape with a dot inside
💱 currency exchange
💲 dollar sign
📛 name badge
📳 vibration mode
📴 mobile phone off
📵 no mobile phones
📶 antenna with bars
🔀 twisted rightwards arrows
🔁 clockwise rightwards and leftwards open circle arrows
🔂 clockwise rightwards and leftwards open circle arrows with circled one overlay
🔃 clockwise downwards and upwards open circle arrows
🔄 anticlockwise downwards and upwards open circle arrows
🔅 low brightness symbol
🔆 high brightness symbol
🔘 radio button
🔙 back with leftwards arrow above
🔚 end with leftwards arrow above
🔛 on with exclamation mark with left right arrow above
🔜 soon with rightwards arrow above
🔝 top with upwards arrow above
🔞 no one under eighteen symbol
🔟 keycap ten
🔠 input symbol for latin capital letters
🔡 input symbol for latin small letters
🔢 input symbol for numbers
🔣 input symbol for symbols
🔤 input symbol for latin letters
🔯 six pointed star with middle dot
🔰 japanese symbol for beginner
🔱 trident emblem
🔲 black square button
🔳 white square button
🔴 red circle
🔵 large blue circle
🔶 large orange diamond
🔷 large blue diamond
🔸 small orange diamond
🔹 small blue diamond
🔺 red triangle up
🔻 red triangle down
🔼 up pointing small red triangle
🔽 down pointing small red triangle
🕉️ om symbol
🕎 menorah with nine branches
🚭 no smoking symbol
🚮 put litter in its place symbol
🚯 do not litter symbol
🚰 potable water symbol
🚱 non potable water symbol
🚳 no bicycles
🚷 no pedestrians
🚸 children crossing
🚹 mens symbol
🚺 womens symbol
🚻 restroom
🚼 baby symbol
🚾 water closet
🛂 passport control
🛃 customs
🛄 baggage claim
🛅 left luggage
🛐 place of worship
🛜 wireless
🟠 large orange circle
🟡 large yellow circle
🟢 large green circle
🟣 large purple circle
🟤 large brown circle
🟥 large red square
🟦 large blue square
🟧 large orange square
🟨 large yellow square
🟩 large green square
🟪 large purple square
🟫 large brown square
🟰 equals sign
🥭 mango
🦰 emoji component red hair
🦱 emoji component curly hair
🦲 emoji component bald
🦳 emoji component white hair
🪯 khanda
0️⃣ keycap 0
1️⃣ keycap 1
2️⃣ keycap 2
3️⃣ keycap 3
4️⃣ keycap 4
5️⃣ keycap 5
6️⃣ keycap 6
7️⃣ keycap 7
8️⃣ keycap 8
9️⃣ keycap 9
#️⃣ keycap hash
*️⃣ keycap star`,
  },
  {
    name: "Flags",
    icon: "🏁",
    emoji: `🏁 chequered flag|finish race
🚩 red flag
🎌 crossed flags
🏴 black flag
🏴‍☠️ pirate flag
🏳️ white flag|surrender
🏳️‍🌈 rainbow flag|pride
🏳️‍⚧️ transgender flag
🏴󠁧󠁢󠁥󠁮󠁧󠁿 england flag
🏴󠁧󠁢󠁳󠁣󠁴󠁿 scotland flag
🏴󠁧󠁢󠁷󠁬󠁳󠁿 wales flag`,
  },
];

export const COUNTRIES =
  "AC AD AE AF AG AI AL AM AO AQ AR AS AT AU AW AX AZ BA BB BD BE BF BG BH BI BJ BL BM BN BO BQ BR BS BT BV BW BY BZ CA CC CD CF CG CH CI CK CL CM CN CO CP CR CU CV CW CX CY CZ DE DG DJ DK DM DO DZ EA EC EE EG EH ER ES ET EU FI FJ FK FM FO FR GA GB GD GE GF GG GH GI GL GM GN GP GQ GR GS GT GU GW GY HK HM HN HR HT HU IC ID IE IL IM IN IO IQ IR IS IT JE JM JO JP KE KG KH KI KM KN KP KR KW KY KZ LA LB LC LI LK LR LS LT LU LV LY MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV MW MX MY MZ NA NC NE NF NG NI NL NO NP NR NU NZ OM PA PE PF PG PH PK PL PM PN PR PS PT PW PY QA RE RO RS RU RW SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS ST SV SX SY SZ TA TC TD TF TG TH TJ TK TL TM TN TO TR TT TV TW TZ UA UG UM UN US UY UZ VA VC VE VG VI VN VU WF WS XK YE YT ZA ZM ZW";
