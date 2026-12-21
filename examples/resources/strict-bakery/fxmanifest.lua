fx_version 'cerulean'
game 'gta5'
lua54 'yes'

description 'cfx-lua-ls example: a bakery in strict CfxLua (cfx.strict "full")'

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
