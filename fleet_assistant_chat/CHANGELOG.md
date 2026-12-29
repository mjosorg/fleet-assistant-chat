# Changelog

## 0.4.1
- Everyone in a public channel can now invite others to it. Until now only the one who made it could, and others got
  a misleading message about the box being offline. Existing channels are mended when the house where they were made
  has updated

## 0.4.0
- The app, its documentation and its messages are now in English. The page is shown in Norwegian when Home
  Assistant or the browser is set to Norwegian
- The settings are now called `name` and `external_address`. What you have already filled in keeps working, so
  nothing needs to be changed
- The integration is unchanged

## 0.3.0
- A new house only needs to connect to one of the houses in a channel. That house vouches for it to the others
- Houses that take part this way are listed under **Other houses** with who vouched for them, and can be
  disconnected. They only see the channels you share
- A house you have disconnected yourself does not get back in without a new code
- All houses in the channel must have 0.3.0 before a new house can join this way. The integration is unchanged
- Removed a harmless error about 127.0.0.1 from the log

## 0.2.0
- Public channels now work across houses: everyone in the house, and in the houses you are connected to, can find
  them and join without an invitation. Both houses must have 0.2.0
- Public channels are now encrypted. Those who join see what is written afterwards
- Existing public channels work as before, but only in the house. Make a new one to include other houses
- The integration is unchanged

## 0.1.1
- Uses less memory: about 170 MB instead of 200 on a box with four cores

## 0.1.0
First release.
- Public channels for everyone in the house, and private, encrypted channels, also with other houses
- Connect to other houses with a one-time code
- Its own Matrix server (Tuwunel 2.1.1) inside the app
