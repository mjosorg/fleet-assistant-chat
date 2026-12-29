# Fleet Assistant Chat

Chat with the people you live with, and with other houses you choose to connect to. The messages are stored in your
own homes, not at a central service.

## Getting started
1. Set **Name of the house** and **External address** in the app's configuration. The address is the one you use for
   Home Assistant from outside, for example `https://home.example.com`. No ports need to be opened.
2. Add the integration, which lets other houses reach the app: copy the folder
   `custom_components/fleet_assistant_chat` from the repository to `/config/custom_components/`, restart Home
   Assistant, and choose **Settings → Devices & services → Add integration → Fleet Assistant Chat**.
3. Start the app and open **Chat** in the menu. The page tells you whether the address works. Choose **Start the
   chat**.

**The address cannot be changed afterwards.** It is part of all the user names.

If you only want to chat within the house, you can skip step 2.

The page follows the language in your Home Assistant profile: Norwegian if that is chosen, otherwise English.

## Channels
| | Who can see it | Storage |
|---|---|---|
| **# Public** | Everyone in the house, and in the houses you are connected to, can find it and join | Encrypted, on the box of each house that takes part |
| **🔒 Private** | Only those who are invited, also from other houses | Encrypted, on the box of each house that takes part |

Choose **Find channels** to see the public channels. Public never means open to the internet, only to houses you have
connected to yourselves. If you connect to a new house, the people there can join too.

Those who join a channel cannot read what was written before.

Public channels made before 0.2.0 are marked "This house only". They never leave the box and are not encrypted.

## Connecting to another house
Choose **Other houses → Make a connection code** and send the code to the other person, who pastes it in at their end.
The code works once, for 24 hours.

**It is enough to be connected to one of the houses in a channel.** When someone in your house joins the channel, that
house vouches for you to the others, and all the houses send directly to each other. The others are then listed under
**Other houses** with who vouched for them. They only see the channels you share, not who else uses the chat or which
other channels you have. You can disconnect them at any time.

- Both houses must have the integration and be reachable from outside.
- People can be invited once they have opened the app.
- If a house is offline, the messages arrive when it is back. That can take a few minutes.
- If a new house joins while another is offline, the two find each other a couple of minutes after the other one is
  back. What is written in those minutes may be missing or locked in the new house.

## Good to know
- **Nothing is included in the Home Assistant backup.** If the box fails, or the app is uninstalled, messages, keys
  and connections are gone. After a restore, the chat must be started and the houses connected again.
- **The keys are on the box.** Someone with full administrator access to the box itself can read the messages.
- **Channel names, who takes part and when something is written are not encrypted** between the houses. If your Home
  Assistant address goes through a proxy, whoever runs it can see this, but not the messages.
- Houses you are connected to can see the names of those who use the chat in your house, and can join the public
  channels.
- A house you are connected to can let new houses into channels you share. Everyone in the channel sees who joins.
- **Everyone who has the app in their menu** can connect and disconnect other houses.
- What you have sent to another house stays there after you have disconnected.
- The app has no notifications on the phone yet. You must open it to see new messages.
- The app uses about 170 MB of memory (RAM) on a box with four cores, such as a Raspberry Pi. Measured on a PC.
