fx_version 'cerulean'
game 'gta5'
lua54 'yes'

description 'cfx-lua-ls example: a bakery written in typed CfxLua (.tlua)'

-- The manifest lists the built .lua files; each sits next to its .tlua.
shared_scripts {
    'shared/types.lua',
    'shared/recipes.lua',
}

client_scripts {
    'client/main.lua',
}

server_scripts {
    'server/oven.lua',
    'server/main.lua',
    'server/mistakes.lua',
}
